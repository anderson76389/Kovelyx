"""Live update UI on a disposable Actions emulator, using the official TV signer."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

from tv_guest_smoke import PACKAGE, adb, assert_login_required, ui_dump

REPO = "anderson76389/Kovelyx"
ANNOUNCEMENTS = ("mise à jour disponible", "update available")
BUTTONS = ("télécharger", "download")


def fetch(url, dest):
    subprocess.run(["curl", "--fail", "--silent", "--show-error", "--location",
                    "--proto", "=https", "--proto-redir", "=https", "--retry", "3",
                    "--max-time", "180", "--output", str(dest), url], check=True, timeout=360)


def identity(tools, apk):
    manifest = subprocess.check_output([tools / "aapt", "dump", "badging", apk], text=True)
    match = re.search(r"versionName='(\d+\.\d+\.\d+)'", manifest)
    if not match or f"package: name='{PACKAGE}'" not in manifest or "application-debuggable" in manifest:
        raise AssertionError("Expected the optimized TV package")
    certs = subprocess.check_output([tools / "apksigner", "verify", "--print-certs", apk], text=True)
    # Match the release gate: apksigner can label certificates by SDK range.
    signers = [line for line in certs.splitlines() if "certificate SHA-256 digest:" in line]
    if not signers:
        raise AssertionError("Missing TV signing identity")
    return "v" + match[1], signers


def verify_package(tag, folder, apk=None):
    name = f"Kovelyx-TV-{tag}-universal.apk"
    url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
    checksum = folder / (name + ".sha256")
    fetch(url + ".sha256", checksum)
    if apk is None:
        apk = folder / name
        fetch(url, apk)
    with apk.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    fields = checksum.read_text().split()
    if (len(fields) != 2 or fields[0].lower() != digest
            or fields[1].removeprefix("*").removeprefix("./") != name):
        raise AssertionError(f"TV package differs from the published checksum for {tag}")
    return apk


def preceding(current, folder):
    releases = folder / "releases.json"
    try:
        fetch(f"https://api.github.com/repos/{REPO}/releases?per_page=30", releases)
        versions = []
        for release in json.loads(releases.read_text()):
            tag = release["tag_name"]
            if release["draft"] or release["prerelease"] or not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
                continue
            if any(a["name"] == f"Kovelyx-TV-{tag}-universal.apk" for a in release["assets"]):
                versions.append(tag)
        def number(tag):
            return tuple(map(int, tag[1:].split(".")))
        return max((v for v in versions if number(v) < number(current)), key=number)
    except (subprocess.CalledProcessError, ValueError):
        # Shared runner IPs can exhaust the anonymous API quota. The APK and
        # its published checksum still have to exist and match the build signer.
        prefix, patch = current.rsplit(".", 1)
        return f"{prefix}.{int(patch) - 1}"


def texts(root):
    return [node.get(attr, "").strip().casefold() for node in root.iter("node")
            if node.get("package") == PACKAGE and node.get("visible-to-user") != "false"
            and node.get("bounds") != "[0,0][0,0]" for attr in ("text", "content-desc")]


def shows_banner(labels, tag):
    return (any(re.search(r"(?<!\w)" + re.escape(tag) + r"(?![\w.])", label) for label in labels)
            and any(term in label for label in labels for term in ANNOUNCEMENTS)
            and any(label in BUTTONS for label in labels))


def capture(output, stage, root):
    ET.ElementTree(root).write(output / f"{stage}.xml", encoding="utf-8")
    adb("shell", "screencap", "-p", "/sdcard/update-banner.png")
    adb("pull", "/sdcard/update-banner.png", str(output / f"{stage}.png"))


def assert_installed(tag):
    package_info = adb("shell", "dumpsys", "package", PACKAGE)
    if f"versionName={tag[1:]}" not in (line.strip() for line in package_info.splitlines()):
        raise AssertionError(f"Expected TV install {tag}")


def launch():
    adb("shell", "am", "force-stop", PACKAGE)
    adb("shell", "monkey", "-p", PACKAGE, "-c", "android.intent.category.LEANBACK_LAUNCHER", "1")
    time.sleep(12)


def check_update_banner(current_apk, output):
    if (os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("GITHUB_REPOSITORY") != REPO
            or adb("shell", "getprop", "ro.kernel.qemu") != "1"):
        raise AssertionError("Only allowed on the repository's disposable emulator")
    tools = max((Path(os.environ["ANDROID_HOME"]) / "build-tools").iterdir(),
                key=lambda p: tuple(int(n) for n in p.name.split(".") if n.isdigit()))
    current, signer = identity(tools, current_apk)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        verify_package(current, folder, current_apk)
        previous = preceding(current, folder)
        older = verify_package(previous, folder)
        if identity(tools, older) != (previous, signer):
            raise AssertionError("TV version or signer differs from expected release")
        print(f"Live TV banner: {previous} -> {current}, verified SHA-256 and signer", flush=True)
        # On an empty emulator "pm path" exits 1. Listing packages succeeds
        # even with zero matches, without masking an actual adb failure.
        installed = adb("shell", "pm", "list", "packages", PACKAGE).splitlines()
        if f"package:{PACKAGE}" in installed:
            adb("uninstall", PACKAGE)
        adb("install", str(older), timeout=180)
        assert_installed(previous)
        for attempt in range(3):
            launch()
            for _ in range(5):
                root = ui_dump("update-before")
                if shows_banner(texts(root), current):
                    break
                time.sleep(4)
            capture(output, f"before-{attempt}", root)
            labels = texts(root)
            tags = re.findall(r"v\d+\.\d+\.\d+", " ".join(labels))
            print(f"UI sample: tags={tags}, notice={any(t in l for t in ANNOUNCEMENTS for l in labels)}, "
                  f"download={any(l in BUTTONS for l in labels)}", flush=True)
            if shows_banner(texts(root), current):
                break
        else:
            raise AssertionError(f"Missing live announcement or download action for {current} on {previous}")
        print(f"PASS: TV banner shows {current}, update available and download action", flush=True)
        adb("shell", "am", "force-stop", PACKAGE)
        adb("install", "-r", str(current_apk), timeout=180)
        assert_installed(current)
        launch()
        root = ui_dump("update-after")
        capture(output, "after-update", root)
        assert_login_required(root)
        if any(term in label for label in texts(root) for term in ANNOUNCEMENTS):
            raise AssertionError("Update banner still visible after upgrade")
        print(f"PASS: TV banner absent after in-place upgrade to {current}", flush=True)
