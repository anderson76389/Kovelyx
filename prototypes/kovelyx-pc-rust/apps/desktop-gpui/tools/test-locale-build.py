#!/usr/bin/env python3
"""Exercise the already-built, trusted native locale build helper across two worktrees."""
import argparse
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def run(helper: Path, crate: Path, key: str, word: str, *, missing=False):
    crate.mkdir(parents=True)
    data = crate.parents[1] / "assets/i18n"
    data.mkdir(parents=True)
    (crate / "locales.keys").write_text(key + "\n", encoding="utf-8")
    (data / "en.json").write_text(json.dumps({key: word} if not missing else {}), encoding="utf-8")
    out = crate / "out"
    out.mkdir()
    env = dict(os.environ, CARGO_MANIFEST_DIR=str(crate), OUT_DIR=str(out))
    p = subprocess.run([str(helper)], env=env, cwd=out, capture_output=True, timeout=10)
    if missing:
        assert p.returncode != 0 and not (out / "locale.rs").exists()
        return
    assert p.returncode == 0, p.stderr.decode(errors="replace")
    actual = (out / "locale.rs").read_text(encoding="utf-8")
    assert actual == f'static MESSAGES:&[(&str,&str,&str)]=&[\n("en","{key}","{word}"),\n];\n'
    assert f"cargo:rerun-if-changed={crate / 'locales.keys'}".encode() in p.stdout


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trusted_build_helper", type=Path, help="Local executable built from this crate's build.rs")
    helper = parser.parse_args().trusted_build_helper.resolve(strict=True)
    with TemporaryDirectory(prefix="nuvio-locale-build-") as tmp:
        base = Path(tmp)
        run(helper, base / "one/apps/desktop-gpui", "first_key", "First")
        run(helper, base / "two/apps/desktop-gpui", "second_key", "Second")
        run(helper, base / "missing/apps/desktop-gpui", "missing_key", "", missing=True)
    print("Both independent worktrees used their own keys and dictionary; missing English key refused.")
