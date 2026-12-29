#!/usr/bin/env python3
"""Refaire la copie locale de Media3 (ExoPlayer) dans third_party/maven.

Usage : python3 scripts/vendor-media3.py            (télécharger ou compléter)
        python3 scripts/vendor-media3.py --check    (vérifier sans réseau)

La version lue est celle des trois fichiers libs.versions.toml. Les binaires et
les sources viennent du dépôt officiel de Google et sont sous licence Apache 2.0.
"""
import argparse
import hashlib
from pathlib import Path
import re
import sys
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
REPOSITORY = ROOT / "third_party" / "maven"
CHECKSUMS = ROOT / "third_party" / "media3.sha256"
OFFICIAL = "https://dl.google.com/dl/android/maven2"
MODULES = (
    "common", "container", "database", "datasource", "datasource-okhttp", "decoder", "effect",
    "exoplayer", "exoplayer-dash", "exoplayer-hls", "exoplayer-rtsp",
    "exoplayer-smoothstreaming", "extractor", "session", "ui",
)
SUFFIXES = (".pom", ".module", ".aar", "-sources.jar")


def catalog_version():
    found = {}
    for app, key in (("tv", "media3"), ("mobile", "androidx-media3"), ("desktop", "androidx-media3")):
        text = (ROOT / "apps" / app / "gradle" / "libs.versions.toml").read_text(encoding="utf-8")
        match = re.search(rf'^{key}\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if not match:
            raise SystemExit(f"Version Media3 introuvable pour {app}")
        found[app] = match.group(1)
    if len(set(found.values())) != 1:
        raise SystemExit(f"Versions Media3 différentes : {found}")
    return next(iter(found.values()))


def expected_files(version):
    for module in MODULES:
        name = f"media3-{module}"
        for suffix in SUFFIXES:
            yield f"androidx/media3/{name}/{version}/{name}-{version}{suffix}"


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def download(version):
    lines = []
    for relative in expected_files(version):
        target = REPOSITORY / relative
        if not target.is_file():
            with urllib.request.urlopen(f"{OFFICIAL}/{relative}", timeout=60) as response:
                content = response.read()
            with urllib.request.urlopen(f"{OFFICIAL}/{relative}.sha256", timeout=60) as response:
                official = response.read().decode("ascii").split()[0]
            if hashlib.sha256(content).hexdigest() != official:
                raise SystemExit(f"Empreinte officielle différente : {relative}")
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(content)
        lines.append(f"{sha256(target)}  {relative}\n")
    CHECKSUMS.write_text("".join(lines), encoding="ascii")


def problems(version, repository=REPOSITORY, checksums=CHECKSUMS):
    recorded = dict(reversed(line.split("  ", 1)) for line in
                    checksums.read_text(encoding="ascii").splitlines() if line)
    result = []
    for relative in expected_files(version):
        path = repository / relative
        if not path.is_file():
            result.append(f"absent : {relative}")
        elif recorded.get(relative) != sha256(path):
            result.append(f"empreinte différente : {relative}")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    version = catalog_version()
    if not args.check:
        download(version)
    errors = problems(version)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        raise SystemExit(f"Copie locale de Media3 {version} incomplète.")
    print(f"OK : Media3 {version}, {len(MODULES)} modules avec leurs sources, copie locale complète.")


if __name__ == "__main__":
    main()
