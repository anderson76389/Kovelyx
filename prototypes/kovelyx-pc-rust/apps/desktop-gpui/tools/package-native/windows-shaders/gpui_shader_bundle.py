#!/usr/bin/env python3
"""Offline export of exact GPUI 0.3.0 Windows Cargo output, not a shader compiler."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import sys
import tempfile
import tomllib

REV = "531fd5df2f7fb9c6f8406f885c5254dfa5755ba9"
CRATE_SHA = "45d177a9bb51b2ce8ec40209b89bee463d9571e4cb6844546ee8455512e07447"
HLSL_SHA = "2ad091dc17a94084f160656f1bedd7fb76dbe0691e6a2908bd952cd94695b8e2"
BUILD_SHA = "9d81ac264619ec43745814060d735ddf5bde8b4576ee5b869655e5b20418ede2"
MANIFEST = "manifest.json"
MAX_OBJECT = 8 * 1024**2
REPARSE = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x400)
STAGES = {
    f"{module}_{suffix}.cso": (f"{module}_{entry}", f"{suffix}_4_1", kind)
    for module in ("quad", "opaque_quad", "shadow", "path_tile", "underline",
                   "monochrome_sprite", "subpixel_sprite", "polychrome_sprite")
    for entry, suffix, kind in (("vertex", "vs", 1), ("fragment", "ps", 0))
}
PIN = dict(crate="gpui_renderer_d3d11", version="0.3.0", revision=REV,
           cargo_registry_sha256=CRATE_SHA, hlsl_normalized_sha256=HLSL_SHA,
           build_rs_normalized_sha256=BUILD_SHA)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(blob):
    return sha256(blob).hexdigest()


def is_sha(value):
    return isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value) is not None


def file_identity(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


def plain(info):
    return not stat.S_ISLNK(info.st_mode) and not getattr(info, "st_file_attributes", 0) & REPARSE


def require_local_windows_path(path):
    if os.name == "nt":
        import ctypes
        # Reject UNC, device paths and Windows-mapped network drives before lstat.
        require(re.fullmatch(r"[a-zA-Z]:", path.drive) is not None, "Use a fixed local drive path")
        drive_type = ctypes.WinDLL("kernel32", use_last_error=True).GetDriveTypeW
        drive_type.argtypes = [ctypes.c_wchar_p]
        drive_type.restype = ctypes.c_uint
        require(drive_type(path.anchor) == 3, "Use a fixed local drive path")

def checked_path(path, directory):
    path = Path(path)
    require(".." not in path.parts, f"Use an explicit path without '..': {path.name}")
    require(not path.drive or path.is_absolute(), "Drive-relative paths are not accepted")
    path = path.absolute()
    require_local_windows_path(path)
    for part in reversed(path.parents):
        info = part.lstat()
        require(plain(info) and stat.S_ISDIR(info.st_mode), f"Unsafe parent directory: {part.name}")
    info = path.lstat()
    mode_check = stat.S_ISDIR if directory else stat.S_ISREG
    require(plain(info) and mode_check(info.st_mode), f"Not a regular non-reparse path: {path.name}")
    return path, info


def read_checked(path, maximum):
    path, initial = checked_path(path, False)
    require(0 < initial.st_size <= maximum and initial.st_nlink == 1,
            f"Missing data, excessive size or hardlinked input: {path.name}")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    with os.fdopen(os.open(path, flags), "rb") as stream:
        opened = os.fstat(stream.fileno())
        require(plain(opened) and stat.S_ISREG(opened.st_mode)
                and file_identity(opened) == file_identity(initial), f"Input changed: {path.name}")
        blob = stream.read(maximum + 1)
        require(len(blob) == initial.st_size
                and file_identity(os.fstat(stream.fileno())) == file_identity(initial),
                f"Input changed while reading: {path.name}")
    checked, latest = checked_path(path, False)
    require(checked == path and file_identity(latest) == file_identity(initial),
            f"Input path changed: {path.name}")
    return blob


def check_token_spans(blob, offset, dwords):
    instruction = 2
    while instruction < dwords:
        (opcode,) = struct.unpack_from("<I", blob, offset + 4 * instruction)
        # Custom-data blocks use a separate full length DWORD.
        if opcode & 0x7ff == 0x35:
            require(instruction + 1 < dwords, "Truncated custom-data instruction")
            (length,) = struct.unpack_from("<I", blob, offset + 4 * (instruction + 1))
            require(length >= 2, "Invalid custom-data instruction length")
        else:
            length = (opcode >> 24) & 0x7f
        require(0 < length <= dwords - instruction, "Invalid shader instruction length")
        instruction += length

def parse_dxbc(blob, kind):
    """Bounded structural sanity check, not instruction semantics or authorship."""
    require(44 <= len(blob) <= MAX_OBJECT and blob[:4] == b"DXBC", "Not nonempty DXBC")
    version, total, count = struct.unpack_from("<III", blob, 20)
    require(version == 1 and total == len(blob), "DXBC version or declared length mismatch")
    floor = 32 + 4 * count
    require(0 < count <= 64 and floor <= total, "DXBC chunk table outside container")
    chunks, spans, tokens = [], [], []
    for i in range(count):
        (offset,) = struct.unpack_from("<I", blob, 32 + 4 * i)
        require(offset >= floor and offset % 4 == 0 and offset + 8 <= total,
                "Invalid DXBC chunk offset")
        tag, span = struct.unpack_from("<4sI", blob, offset)
        end = offset + 8 + span
        require(end <= total and all(32 <= c <= 126 for c in tag), "Invalid DXBC chunk length/tag")
        spans.append((offset, end))
        chunks.append(tag.decode("ascii"))
        require(tag != b"DXIL", "DXIL is not FXC Shader Model 4.1")
        if tag in (b"SHDR", b"SHEX"):
            require(span >= 12 and span % 4 == 0, "Invalid DXBC shader token payload")
            version_token, dwords = struct.unpack_from("<II", blob, offset + 8)
            require(version_token == ((kind << 16) | 0x41), "Expected vertex/pixel Shader Model 4.1")
            require(dwords == span // 4, "Shader token length mismatch")
            check_token_spans(blob, offset + 8, dwords)
            tokens.append(tag.decode("ascii"))
    for (_, end), (start, _) in zip(sorted(spans), sorted(spans)[1:]):
        require(end <= start, "Overlapping or aliased DXBC chunks")
    require(len(tokens) == 1, "Exactly one DXBC shader token stream required")
    return dict(container="DXBC", chunk_tags=chunks, shader_chunk=tokens[0])


def object_info(name, blob):
    entry, profile, kind = STAGES[name]
    return dict(bytes=len(blob), sha256=digest(blob), entry=entry, profile=profile,
                **parse_dxbc(blob, kind))


def pinned_source(lock, crate):
    locked = tomllib.loads(read_checked(lock, 8 * 1024**2).decode("utf-8"))
    renderers = [r for r in locked["package"] if r["name"] == PIN["crate"]]
    require(len(renderers) == 1 and
            {k: renderers[0].get(k) for k in ("version", "source", "checksum")} ==
            {"version": PIN["version"], "source": "registry+https://github.com/rust-lang/crates.io-index",
             "checksum": CRATE_SHA}, "Wrong renderer in Cargo.lock")
    crate, _ = checked_path(crate, True)
    revision = json.loads(read_checked(crate / ".cargo_vcs_info.json", 65536))["git"]["sha1"]
    require(revision == REV, "Wrong renderer revision")
    source = crate / "src" / "shaders.hlsl"
    hlsl = read_checked(source, MAX_OBJECT)
    build = read_checked(crate / "build.rs", MAX_OBJECT)
    require(digest(hlsl.replace(b"\r\n", b"\n")) == HLSL_SHA
            and digest(build.replace(b"\r\n", b"\n")) == BUILD_SHA,
            "HLSL or build.rs differs from locked renderer")
    return source, hlsl


def contents(directory, is_bundle):
    required = set(STAGES) | ({MANIFEST} if is_bundle else set())
    found = {p.name for p in directory.iterdir()}
    relevant = found if is_bundle else {n for n in found if n.lower().endswith(".cso")}
    require(relevant == required, "Input must contain exactly the expected shader filenames")


def compiler_metadata(exe, expected, sdk):
    require(is_sha(expected), "Provide the trusted operator-verified lower-case FXC SHA-256")
    require(re.fullmatch(r"10\.0\.\d{1,8}\.\d{1,8}", sdk) is not None, "Invalid Windows SDK version")
    exe, _ = checked_path(exe, False)
    require(exe.name.lower() == "fxc.exe" and exe.parent.name.lower() in ("x64", "x86", "arm64")
            and exe.parent.parent.name == sdk, "FXC must be from the versioned Windows SDK bin layout")
    exe_bytes = read_checked(exe, 64 * 1024**2)
    require(exe_bytes[:2] == b"MZ" and digest(exe_bytes) == expected, "FXC file differs from trusted input")
    return exe, dict(name="fxc.exe", sdk_version=sdk, host_arch=exe.parent.name.lower(),
                     sha256=expected, optimization="/O3", provenance="operator-verified Windows SDK FXC",
                     byte_exact_recompile=True)


def validate_compiler(manifest):
    compiler = manifest["compiler"]
    require(set(compiler) == {"name","sdk_version","host_arch","sha256","optimization",
                             "provenance","byte_exact_recompile"}, "Wrong provenance record fields")
    require(compiler["name"] == "fxc.exe"
            and re.fullmatch(r"10\.0\.\d{1,8}\.\d{1,8}", compiler["sdk_version"]) is not None
            and compiler["host_arch"] in ("x64", "x86", "arm64") and is_sha(compiler["sha256"])
            and compiler["optimization"] == "/O3" and compiler["byte_exact_recompile"] is True
            and compiler["provenance"] == "operator-verified Windows SDK FXC", "Wrong FXC provenance")


def export(args):
    require(os.name == "nt" and sys.version_info >= (3, 13),
            "Export requires native Windows with Python 3.13+ and trusted, preinstalled FXC")
    source, hlsl = pinned_source(args.lock, args.crate)
    cargo_out, _ = checked_path(args.cargo_out, True)
    require(cargo_out.name == "out" and re.fullmatch(r"gpui_renderer_d3d11-[a-f0-9]+", cargo_out.parent.name)
            and cargo_out.parent.parent.name == "build"
            and cargo_out.parent.parent.parent.name == "release", "Provide the real release Cargo OUT_DIR")
    contents(cargo_out, False)
    exe, compiler = compiler_metadata(args.fxc, args.fxc_sha256, args.sdk_version)
    dest = Path(args.dest)
    parent, _ = checked_path(dest.parent, True)
    require(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,80}", dest.name) is not None
            and not dest.name.endswith(".") and not os.path.lexists(parent / dest.name),
            "Destination must be new and inside an existing private directory")
    dest = parent / dest.name
    objects, blobs = {}, {}
    with tempfile.TemporaryDirectory(prefix="gpui-fxc-reproduce-", dir=parent) as temp:
        for name, (entry, profile, _) in STAGES.items():
            existing = read_checked(cargo_out / name, MAX_OBJECT)
            objects[name] = object_info(name, existing)
            output = Path(temp, name)
            completion = subprocess.run(
                [str(exe), "/nologo", "/T", profile, "/E", entry, "/Fo", str(output), "/O3",
                 str(source)],
                cwd=temp, capture_output=True, timeout=30, check=False,
            )
            require(completion.returncode == 0, f"FXC failed on pinned entry {entry} (not exported)")
            rebuilt = read_checked(output, MAX_OBJECT)
            require(existing == rebuilt, f"Cargo output does not match SDK reproduction: {name}")
            blobs[name] = existing
    require(read_checked(source, MAX_OBJECT) == hlsl, "Pinned HLSL changed during export")
    require(compiler_metadata(exe, args.fxc_sha256, args.sdk_version)[1] == compiler, "FXC changed")
    manifest = dict(schema=1, pin=PIN, hlsl_raw_sha256=digest(hlsl), compiler=compiler, objects=objects)
    encoded = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")
    # New directory only; remove only files created by this invocation upon a failure.
    dest.mkdir(mode=0o700, exist_ok=False)
    created = []
    try:
        for name, blob in (*blobs.items(), (MANIFEST, encoded)):
            with (dest / name).open("xb") as file:
                created.append(dest / name)
                file.write(blob)
    except OSError:
        for file in created:
            file.unlink()
        dest.rmdir()
        raise
    print(f"Exported exactly {len(objects)} reproduced shaders; manifest SHA-256 {digest(encoded)}")


def verify(args):
    require(is_sha(args.manifest_sha256), "Supply the manifest SHA-256 from the trusted producer")
    directory, _ = checked_path(args.bundle, True)
    contents(directory, True)
    encoded = read_checked(directory / MANIFEST, 128 * 1024)
    require(digest(encoded) == args.manifest_sha256, "Manifest digest does not match trusted producer value")
    manifest = json.loads(encoded)
    require(set(manifest) == {"schema", "pin", "hlsl_raw_sha256", "compiler", "objects"}
            and manifest["schema"] == 1 and manifest["pin"] == PIN
            and is_sha(manifest["hlsl_raw_sha256"]), "Wrong bundle schema or input pin")
    validate_compiler(manifest)
    require(set(manifest["objects"]) == set(STAGES), "Wrong manifest object set")
    for name in STAGES:
        blob = read_checked(directory / name, MAX_OBJECT)
        require(object_info(name, blob) == manifest["objects"][name],
                f"Object differs from producer manifest: {name}")
    print("Verified 16 pinned DXBC objects against the supplied manifest digest (not a runtime test)")


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="command", required=True)
    pack = commands.add_parser("export", help="native Windows, recompile with trusted preinstalled FXC")
    for flag in ("lock", "crate", "cargo-out", "fxc", "fxc-sha256", "sdk-version", "dest"):
        pack.add_argument("--"+flag, required=True)
    check = commands.add_parser("verify", help="offline transfer-integrity and structural checks")
    for flag in ("bundle", "manifest-sha256"):
        check.add_argument("--"+flag, required=True)
    args = cli.parse_args(argv)
    try:
        (export if args.command == "export" else verify)(args)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as err:
        cli.exit(1, f"Shader bundle rejected: {err}\n")


if __name__ == "__main__":
    main()
