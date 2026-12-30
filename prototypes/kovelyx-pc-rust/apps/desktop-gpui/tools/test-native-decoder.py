#!/usr/bin/env python3
"""Run the native debug player tests using exactly the test-playback.sh media recipes.

No downloaded media, app launch, account state, artifact upload, or installed-player change.
The caller supplies the library and FFmpeg installed by the runner's trusted package manager.
"""
import argparse
import hashlib
import os
import re
from pathlib import Path
import subprocess
import tempfile


def run(argv, *, env=None, timeout=180):
    subprocess.run(argv, env=env, check=True, timeout=timeout)


def fixtures(ffmpeg, folder):
    clip = folder / "gpui-test.mkv"
    uhd = folder / "gpui-uhd.mkv"
    for filename, body in (
        ("captions.srt", "Subtitle test"),
        ("captions-fr.srt", "French fixture"),
        ("captions-fr-forced.srt", "[MUSIC]\nForced French fixture"),
    ):
        (folder / filename).write_bytes(
            ("1\n00:00:03,000 --> 00:00:08,000\n" + body + "\n").encode("utf-8")
        )
    run([str(ffmpeg), "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=480x270:rate=24",
         "-f", "lavfi", "-i", "sine=frequency=440", "-f", "lavfi", "-i", "sine=frequency=880",
         "-i", str(folder / "captions.srt"), "-i", str(folder / "captions-fr.srt"),
         "-i", str(folder / "captions-fr-forced.srt"),
         "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:s", "-map", "4:s", "-map", "5:s",
         "-t", "20", "-c:v", "mpeg4", "-q:v", "3", "-c:a", "aac", "-c:s", "srt",
         "-metadata:s:a:0", "title=Audio 1", "-metadata:s:a:0", "language=eng",
         "-metadata:s:a:1", "title=Audio 2", "-metadata:s:a:1", "language=fra",
         "-metadata:s:s:0", "language=eng", "-metadata:s:s:1", "language=fra",
         "-metadata:s:s:2", "language=fra", "-disposition:s:2", "forced", str(clip)])
    run([str(ffmpeg), "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=red:size=3840x2160:rate=2",
         "-t", "2", "-c:v", "ffv1", "-threads", "2", str(uhd)])
    return clip, uhd


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--libmpv", type=Path, required=True)
    parser.add_argument("--ffmpeg", type=Path, required=True)
    args = parser.parse_args()
    lib = args.libmpv.resolve(strict=True)
    ffmpeg = args.ffmpeg.resolve(strict=True)
    if not args.libmpv.is_absolute() or not args.ffmpeg.is_absolute() or not lib.is_file() or not ffmpeg.is_file():
        raise SystemExit("Require absolute installed library and executable paths")
    for path in (lib, ffmpeg):
        with path.open("rb") as fp:
            digest = hashlib.file_digest(fp, "sha256").hexdigest()
        print(f"SHA256 {digest}  {path}", flush=True)
    run([str(ffmpeg), "-version"])
    env = os.environ.copy()
    # Do not lose the runner's known Rust toolchain when creating an isolated test HOME.
    env.setdefault("CARGO_HOME", str(Path.home() / ".cargo"))
    env.setdefault("RUSTUP_HOME", str(Path.home() / ".rustup"))
    with tempfile.TemporaryDirectory(prefix="nuvio-decoder-") as name:
        work = Path(name)
        for key in ("HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME",
                    "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "APPDATA", "LOCALAPPDATA"):
            dest = work / key.lower()
            dest.mkdir(mode=0o700)
            env[key] = str(dest)
        # Some fixture tests invoke ffmpeg by basename. Resolve it to the same installed directory.
        env["PATH"] = str(args.ffmpeg.parent) + os.pathsep + env["PATH"]
        env["NUVIO_LIBMPV_PATH"] = str(lib)
        env["NUVIO_TEST_EXPECT_LIBMPV"] = str(lib)
        clip, uhd = fixtures(ffmpeg, work)
        env["NUVIO_TEST_CLIP"] = str(clip)
        env["NUVIO_TEST_UHD"] = str(uhd)
        result = subprocess.run(
            ["cargo", "test", "--locked", "--bin", "nuvio-gpui", "player::tests::real_", "--", "--ignored",
             "--nocapture", "--test-threads=1"],
            env=env, timeout=720, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            encoding="utf-8", errors="replace",
        )
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        expected_tests = (
            "real_error_then_open_valid_source",
            "real_profile_uses_language_and_none_is_off",
            "real_profile_strip_sdh_keeps_dialogue",
            "real_profile_plain_subtitle_rendering_controls",
            "real_decoder_stream_info_reports_small_and_uhd_software_samples",
            "real_media_chapter_skip",
            "real_uhd_unread_frame_backpressure",
            "real_uhd_surface",
            "real_video_pause_seek_resume_and_close",
        )
        if any(f"test player::tests::{test} ..." not in result.stdout for test in expected_tests):
            raise SystemExit("Expected native decoder fixture case missing from test output")
        if result.stdout.count("Verified libmpv client API") < 2:
            raise SystemExit("Did not observe actual libmpv identity checks for both resolutions")
        passes = re.findall(r"test result: ok\. (\d+) passed; 0 failed", result.stdout)
        if sum(int(value) for value in passes) < len(expected_tests):
            raise SystemExit("Expected decoder fixture pass count not reached")


if __name__ == "__main__":
    main()
