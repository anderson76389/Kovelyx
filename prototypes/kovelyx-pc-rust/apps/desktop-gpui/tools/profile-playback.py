"""Measure the portable libmpv image path (not display/GPU FPS) on generated media."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile
import time

APP = Path(__file__).resolve().parents[1]
CYCLE = re.compile(r"PROFILE_CYCLE cycle=(\d+) first_ms=(\d+) eof_ms=(\d+) teardown_ms=(\d+) observed=(\d+)")
PREP = re.compile(r"CPU surface: frames=(\d+) BGRA-bytes=(\d+) prepare-total-ms=(\d+) prepare-max-us=(\d+) prepare-buckets=\[([\d, ]+)\]")


def build(profile):
    cmd = ["cargo", "test", "--no-run", "--locked", "--message-format=json"]
    if profile == "release":
        cmd.append("--release")
    binary = None
    with subprocess.Popen(cmd, cwd=APP, stdout=subprocess.PIPE, text=True) as cargo:
        for line in cargo.stdout:
            msg = json.loads(line)
            if msg.get("reason") == "compiler-message":
                print(msg["message"].get("rendered", ""), file=sys.stderr, end="")
            if (msg.get("reason") == "compiler-artifact" and msg.get("executable")
                    and msg["profile"]["test"] and msg["target"]["name"].replace("_", "-") == "nuvio-gpui"):
                binary = msg["executable"]
        if cargo.wait() != 0 or not binary:
            raise SystemExit("Could not build the GPUI test executable")
    return binary


def measure(binary, env, log, timeout):
    start = time.monotonic()
    with log.open("wb") as out:
        child = subprocess.Popen([binary, "--exact", "player::tests::profile_portable_surface",
                                  "--ignored", "--nocapture", "--test-threads=1"],
                                 cwd=APP, env=env, stdout=out, stderr=subprocess.STDOUT)
        usage = None
        try:
            if hasattr(os, "wait4"):
                # Per-child usage: exclude Cargo and FFmpeg fixture generation.
                while True:
                    pid, status, usage = os.wait4(child.pid, os.WNOHANG)
                    if pid:
                        child.returncode = os.waitstatus_to_exitcode(status)
                        break
                    if time.monotonic() - start > timeout:
                        raise subprocess.TimeoutExpired(child.args, timeout)
                    time.sleep(0.05)
            else:
                child.wait(timeout=timeout)
        finally:
            if child.returncode is None:
                child.kill()
                child.wait()
    data = log.read_text(errors="replace")
    if child.returncode:
        raise SystemExit("Profiling fixture failed:\n" + "\n".join(data.splitlines()[-24:]))
    elapsed = time.monotonic() - start
    process = {"wall_seconds": round(elapsed, 3)}
    if usage is not None:
        process.update(user_cpu_seconds=round(usage.ru_utime, 3), system_cpu_seconds=round(usage.ru_stime, 3),
                       mean_cpu_cores=round((usage.ru_utime + usage.ru_stime) / elapsed, 3))
        if sys.platform in ("darwin", "linux"):
            process["peak_rss_bytes"] = int(usage.ru_maxrss) * (1 if sys.platform == "darwin" else 1024)
    return data, process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--size", choices=("1920x1080", "3840x2160"), default="3840x2160")
    parser.add_argument("--cycles", type=int, choices=range(1, 6), default=3)
    parser.add_argument("--profile", choices=("dev", "release"), default="release")
    parser.add_argument("--software", action="store_true", help="force software decoding, not just software presentation")
    options = parser.parse_args()
    binary = build(options.profile)
    with tempfile.TemporaryDirectory(prefix="nuvio-gpui-profile-") as directory:
        clip = Path(directory) / "generated.mkv"
        subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", f"testsrc2=size={options.size}:rate=24",
                        "-t", "6", "-an", "-c:v", "mpeg4", "-g", "24", "-q:v", "5", "-threads", "2",
                        str(clip)], check=True)
        env = dict(os.environ, NUVIO_GPUI_DIAGNOSTICS="1", NUVIO_TEST_PROFILE_CLIP=str(clip),
                   NUVIO_TEST_PROFILE_SIZE=options.size, NUVIO_TEST_PROFILE_CYCLES=str(options.cycles))
        if options.software:
            env["NUVIO_GPUI_HWDEC"] = "no"
        data, process = measure(binary, env, Path(directory) / "profile.log", options.cycles * 45 + 20)
    cycles = []
    observed = CYCLE.findall(data)
    prepared = PREP.findall(data)
    if len(observed) != options.cycles or len(prepared) != options.cycles:
        raise SystemExit("Incomplete profile data; no benchmark reported")
    post_close = {int(i): int(rss) for i, rss in re.findall(r"PROFILE_CLOSED_RSS cycle=(\d+) bytes=(\d+)", data)}
    image_owners = {int(i): (int(count), int(retained)) for i, count, retained in re.findall(
        r"PROFILE_CLOSED_IMAGES cycle=(\d+) observed=(\d+) retained=(\d+)", data)}
    for obs, prep in zip(observed, prepared):
        cycle, first, eof, teardown, count = map(int, obs)
        frames, size, busy, slowest = map(int, prep[:4])
        buckets = [int(n) for n in prep[4].split(",")]
        if len(buckets) != 5 or sum(buckets) != frames:
            raise SystemExit("Invalid timing histogram")
        if image_owners.get(cycle) != (count, 0):
            raise SystemExit("Incomplete image owner teardown proof; no benchmark reported")
        cycles.append(dict(cycle=cycle, first_full_size_ms=first, eof_ms=eof, teardown_ms=teardown,
                           observed_latest_frames=count, prepared_frames=frames, prepared_bytes=size,
                           observed_cpu_image_owners_after_close=image_owners[cycle][1],
                           rss_after_close_bytes=post_close.get(cycle),
                           prepare_total_ms=busy, prepare_max_us=slowest, prepare_buckets=buckets))
    print(json.dumps({"scope": "offscreen libmpv to GPUI image; no GPU upload, display or audio device",
                      "os": platform.system(), "arch": platform.machine(), "cargo_profile": options.profile,
                      "fixture": {"size": options.size, "fps": 24, "seconds": 6, "codec": "mpeg4"},
                      "reported_decoders": sorted(set(re.findall(r"hwdec-current=(\S+)", data))),
                      "prepare_bucket_upper_us": [4000, 8000, 16667, 33333, None],
                      "test_process": process, "cycles": cycles}, indent=2))


if __name__ == "__main__":
    main()
