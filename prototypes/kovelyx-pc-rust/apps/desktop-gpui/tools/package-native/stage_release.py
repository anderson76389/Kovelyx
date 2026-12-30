#!/usr/bin/env python3
"""Stage GPUI package metadata offline. This never signs, downloads, installs, or publishes."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import stat
import tempfile
import tomllib

VERSION = tomllib.loads((Path(__file__).resolve().parents[2] / "Cargo.toml").read_text(
    encoding="utf-8"
))["package"]["version"]


def stage(sources, output, version=VERSION):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9]+(?:[.-][A-Za-z0-9]+)*)?", version):
        raise ValueError("Unsupported GPUI package version.")
    v = re.escape(version)
    identities = {
        ("linux", "deb"): rf"kovelyx-essai_{v}_(amd64|arm64)\.deb",
        ("linux", "rpm"): rf"kovelyx-essai-{v}\.(x86_64|aarch64)\.rpm",
        ("linux", "appimage"): rf"Kovelyx-Essai-{v}-(x86_64|aarch64)\.AppImage",
        ("linux", "appimage-zsync"): rf"Kovelyx-Essai-{v}-(x86_64|aarch64)\.AppImage\.zsync",
        ("linux", "flatpak"): rf"Kovelyx-Essai-{v}-(x86_64|aarch64)\.flatpak",
        ("windows", "installer"): rf"Kovelyx-Essai-{v}-(x64|arm64)-Setup\.exe",
        ("macos", "dmg"): rf"Kovelyx-Essai-{v}-(x86_64|arm64|universal)\.dmg",
    }
    # Each platform names its processors in its own way.
    archs = {("linux", "x86_64"): "amd64", ("linux", "aarch64"): "arm64"}
    selected = {}
    for source in sources:
        forms = ((kind, re.fullmatch(pattern, source.name)) for kind, pattern in identities.items())
        match = next((((os, form), found[1]) for (os, form), found in forms if found), None)
        if not match:
            raise ValueError(f"Expected a GPUI installer for version {version}: {source.name}")
        (os, form), arch = match
        match = (os, archs.get((os, arch), arch), form)
        if match in selected:
            raise ValueError(f"Duplicate {form} for {match[0]}/{match[1]}.")
        if not stat.S_ISREG(source.lstat().st_mode):
            raise ValueError(f"Expected a regular installer, not a link: {source.name}")
        selected[match] = source
    if not selected:
        raise ValueError("Select at least one GPUI installer.")
    if output.exists() or output.is_symlink():
        raise ValueError("Output directory already exists.")

    metadata = {
        "schema": 1,
        "product": "kovelyx-essai",
        "version": version,
        "authorization": "local-staging-only",
        "artifacts": [],
    }
    with tempfile.TemporaryDirectory(prefix=".nuvio-release-", dir=output.parent) as tmp:
        staging = Path(tmp)
        for (os, arch, form), source in sorted(selected.items()):
            copy = staging / source.name
            shutil.copyfile(source, copy)
            size = copy.stat().st_size
            if size == 0:
                raise ValueError(f"Empty installer: {source.name}")
            with copy.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            metadata["artifacts"].append({
                "platform": os, "arch": arch, "format": form, "file": source.name, "bytes": size, "sha256": digest,
            })
        checksums = "".join(f"{a['sha256']}  {a['file']}\n" for a in metadata["artifacts"])
        (staging / "SHA256SUMS").write_text(checksums, encoding="utf-8", newline="\n")
        (staging / "gpui-release.json").write_text(
            json.dumps(metadata, indent=2) + "\n", encoding="utf-8", newline="\n",
        )
        output.mkdir(exist_ok=False)
        moved = []
        try:
            # Manifest last: only a complete output is identified as a staged release.
            for name in [*(a["file"] for a in metadata["artifacts"]), "SHA256SUMS", "gpui-release.json"]:
                (staging / name).rename(output / name)
                moved.append(name)
        except OSError:
            for name in reversed(moved):
                (output / name).unlink()
            output.rmdir()
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="New directory in a local existing parent")
    parser.add_argument("artifacts", nargs="+", type=Path, help="Built GPUI installers (not application binaries)")
    args = parser.parse_args()
    try:
        stage(args.artifacts, args.output)
    except (OSError, ValueError) as err:
        parser.exit(1, f"GPUI release staging failed: {err}\n")
    print(args.output / "gpui-release.json")


if __name__ == "__main__":
    main()
