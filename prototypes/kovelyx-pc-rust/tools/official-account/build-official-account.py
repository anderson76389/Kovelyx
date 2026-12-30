#!/usr/bin/env python3
"""Build a native desktop executable with operator-published PUBLIC config."""
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import urllib.request

SOURCE = "https://raw.githubusercontent.com/NuvioMedia/self-host/30f156807ae77b2aec80b091b0d513841a25ab91/.env.example"
PIN = "21ac375b11e8ba01d7f04f20505e47e730c9f669"
HOST = "https://api.nuvio.tv"
KEY_NAME = "NUVIO_CLOUD_PUBLISHABLE_KEY"
URL_NAME = "NUVIO_CLOUD_URL"
MAX_BYTES = 65536
KEY = re.compile(r"sb_publishable_[A-Za-z0-9_-]+\Z", re.ASCII)
TARGETS = {
    ("win32", "Windows", "X64"): "x86_64-pc-windows-msvc",
    ("linux", "Linux", "X64"): "x86_64-unknown-linux-gnu",
    ("darwin", "macOS", "ARM64"): "aarch64-apple-darwin",
    ("darwin", "macOS", "X64"): "x86_64-apple-darwin",
}


class Refused(ValueError):
    pass


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise Refused("unexpected public config redirect")


def extract(raw, pin=PIN):
    actual = hashlib.sha1(f"blob {len(raw)}\0".encode("ascii") + raw).hexdigest()
    if not raw or len(raw)>MAX_BYTES or actual!=pin:
        raise Refused("pinned public example blob mismatch")
    found = {}
    try:
        # Hash entire example, but interpret only the two operator-published
        # exact field names. Never display the example, or inspect other keys.
        for line in raw.decode("utf-8").splitlines():
            name, sep, value = line.partition("=")
            if not sep or name not in (KEY_NAME, URL_NAME):
                continue
            if name in found:
                raise Refused("duplicate public config field")
            found[name]=value
    except UnicodeError:
        raise Refused("operator example is not UTF-8") from None
    if set(found)!={KEY_NAME,URL_NAME}:
        raise Refused("expected two exact public client fields")
    if found[URL_NAME]!=HOST:
        raise Refused("official endpoint differs from approved operator origin")
    key=found[KEY_NAME]
    if len(key)!=46 or KEY.fullmatch(key) is None:
        raise Refused("official published key does not match approved publishable-key shape")
    return found[URL_NAME],key


def receive():
    opener=urllib.request.build_opener(NoRedirect())
    try:
        with opener.open(urllib.request.Request(SOURCE,headers={"User-Agent":"Nuvio-GPUI-public-config-build/1"}),timeout=30) as resp:
            if resp.status!=200 or resp.geturl()!=SOURCE:
                raise Refused("unexpected operator config response")
            raw=resp.read(MAX_BYTES+1)
    except Exception:
        raise Refused("could not fetch pinned public operator example") from None
    return extract(raw)


def main(profile="release"):
    if profile not in ("release","dist"):
        raise Refused("unknown build profile")
    runner = (sys.platform, os.environ.get("RUNNER_OS"), os.environ.get("RUNNER_ARCH"))
    triple = TARGETS.get(runner)
    if (os.environ.get("GITHUB_REPOSITORY") != "haaihond/NuvioDesktop-rs"
            or os.environ.get("GITHUB_REF") != "refs/heads/main"
            or os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted"
            or not triple or os.environ.get("TARGET") != triple):
        raise Refused("requires a designated native GitHub-hosted runner on main")
    if any(os.environ.get(name) for name in ("SUPABASE_URL","SUPABASE_ANON_KEY","SUPABASE_FALLBACK_URL")):
        raise Refused("unexpected preexisting account configuration")
    target=Path(os.environ["CARGO_TARGET_DIR"])
    root=Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    if not target.is_absolute() or target.exists() or not target.parent.resolve(strict=True).is_relative_to(root):
        raise Refused("expected a fresh dedicated account build target")
    url,key=receive()
    print("Approved public operator config blob and client key type verified.",flush=True)
    env=os.environ.copy()
    env.update(SUPABASE_URL=url,SUPABASE_ANON_KEY=key,SUPABASE_FALLBACK_URL="")
    # Do not place public config in runner files, GitHub env, workflow outputs,
    # command line or logs. It enters the reviewed compiler process only.
    subprocess.run(["cargo", "build", "--frozen", "--timings", "--profile", profile,
                    "--target", triple, "--bin", "nuvio-gpui"], env=env, check=True)
    program = "nuvio-gpui.exe" if sys.platform == "win32" else "nuvio-gpui"
    src = target / triple / profile / program
    # Prove this compiled binary contains the two explicitly approved public values.
    binary_bytes=src.read_bytes()
    if url.encode("ascii") not in binary_bytes or key.encode("ascii") not in binary_bytes:
        raise Refused("compiled public client configuration not present")
    del binary_bytes
    if sys.platform == "win32":
        stage = root / "official-account-artifact"
        stage.mkdir(exist_ok=False)
        shutil.copyfile(src, stage / "nuvio-gpui-account-enabled.exe")
    print("Account-enabled executable verified.", flush=True)


if __name__=="__main__":
    try:
        main(*sys.argv[1:2])
    except Refused as e:
        print("Official public config refused: "+str(e),file=sys.stderr)
        sys.exit(2)
