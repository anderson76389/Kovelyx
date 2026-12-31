#!/usr/bin/env python3
"""Version relais pour les TV restées en 1.1.1378 ou avant.

Ces APK optimisés cherchent seulement des tags « tv-v… » alors que les
versions communes s'appellent « v… » : ils se croient à jour pour toujours.
Le relais republie, sans le modifier, un APK TV officiel sous le nom qu'ils
attendent. Une fois ce relais installé, l'application suit les versions « v… ».
"""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

REPOSITORY = "anderson76389/Kovelyx"
PACKAGE = "com.kovelyx.tv.debug"
SOURCE_TAG = "v1.1.1405"
BRIDGE_TAG = "tv-" + SOURCE_TAG
# Dernière version de transition publique encore concernée : même clé exigée.
STRANDED_TAG = "v1.1.1167"
# Les versions mobile et PC lisent aussi le titre : il ne doit pas être un numéro seul.
TITLE = f"Kovelyx TV {SOURCE_TAG[1:]} — relais pour les anciennes TV"
NOTES = f"""- Votre TV peut de nouveau recevoir les mises à jour de Kovelyx.
- Après cette installation, Kovelyx proposera directement les versions suivantes.

Relais réservé aux TV restées en version 1.1.1378 ou antérieure. L'APK est identique à celui de la version {SOURCE_TAG}.
"""


def apk_name(tag):
    return f"Kovelyx-TV-{tag}-universal.apk"


def expected_assets():
    return {apk_name(BRIDGE_TAG), apk_name(BRIDGE_TAG) + ".sha256"}


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True)


def find_release(tag):
    releases = json.loads(gh("api", f"repos/{REPOSITORY}/releases?per_page=100"))
    return next((r for r in releases if r["tag_name"] == tag), None)


def download_official(tag, folder):
    name = apk_name(tag)
    gh("release", "download", tag, "--repo", REPOSITORY, "--pattern", name,
       "--pattern", name + ".sha256", "--dir", str(folder))
    apk = folder / name
    if (folder / (name + ".sha256")).read_text(encoding="utf-8").split() != [digest(apk), name]:
        raise RuntimeError("APK TV différent de son empreinte officielle : " + name)
    return apk


def identity(tools, apk):
    badging = subprocess.check_output([str(tools / "aapt"), "dump", "badging", str(apk)], text=True)
    package = re.search(r"^package: name='([^']+)' versionCode='(\d+)' versionName='([^']+)'", badging)
    output = subprocess.check_output([str(tools / "apksigner"), "verify", "--print-certs", str(apk)], text=True)
    signers = [line for line in output.splitlines() if "certificate SHA-256 digest:" in line]
    if not package or package[1] != PACKAGE or not signers:
        raise RuntimeError("APK TV Kovelyx non reconnu : " + apk.name)
    return int(package[2]), package[3], signers


def verify_can_replace(stranded, bridge):
    if bridge[1] != SOURCE_TAG[1:] or bridge[0] <= stranded[0]:
        raise RuntimeError("Le relais n'est pas plus récent que les versions bloquées")
    if bridge[2] != stranded[2]:
        raise RuntimeError("Signature différente : le relais obligerait à désinstaller Kovelyx")


def prepare(source, folder):
    """Copie exacte de l'APK, avec l'empreinte associée à son nouveau nom."""
    target = folder / apk_name(BRIDGE_TAG)
    source.rename(target)
    (folder / (target.name + ".sha256")).write_text(f"{digest(target)}  {target.name}\n", encoding="utf-8")
    return target


def verify_published(release, apk_digest, draft):
    if not release or bool(release.get("draft")) != draft or release.get("prerelease"):
        raise RuntimeError("Relais TV absent ou dans un état inattendu")
    assets = {a["name"]: a for a in release.get("assets", [])}
    if set(assets) != expected_assets() or any(a.get("state") != "uploaded" for a in assets.values()):
        raise RuntimeError("Fichiers du relais TV incomplets ou inattendus")
    if assets[apk_name(BRIDGE_TAG)].get("digest") != "sha256:" + apk_digest:
        raise RuntimeError("L'APK du relais TV n'est pas celui de la version officielle")


def wait_verified(apk_digest, draft):
    for attempt in range(12):
        try:
            return verify_published(find_release(BRIDGE_TAG), apk_digest, draft)
        except RuntimeError:
            if attempt == 11:
                raise
            time.sleep(5)


def main():
    publish = sys.argv[1:] == ["--publish"]
    if os.environ.get("GITHUB_REPOSITORY") != REPOSITORY:
        raise RuntimeError("Dépôt de publication inattendu")
    release = find_release(BRIDGE_TAG)
    if release and not release["draft"]:
        # Le relais est permanent : la version d'origine peut avoir été nettoyée depuis.
        if {a["name"] for a in release["assets"]} != expected_assets():
            raise RuntimeError("Relais TV déjà publié mais incomplet")
        print(f"Relais TV déjà en ligne : {BRIDGE_TAG}")
        return
    tools = max((Path(os.environ["ANDROID_HOME"]) / "build-tools").iterdir(),
                key=lambda p: tuple(int(n) for n in p.name.split(".") if n.isdigit()))
    with tempfile.TemporaryDirectory(prefix="kovelyx-tv-bridge-") as directory:
        folder = Path(directory)
        source = download_official(SOURCE_TAG, folder)
        verify_can_replace(identity(tools, download_official(STRANDED_TAG, folder)), identity(tools, source))
        apk = prepare(source, folder)
        apk_digest = digest(apk)
        print(f"PASS : {apk.name} remplace {STRANDED_TAG} sans désinstallation.", flush=True)
        if not publish:
            print("Contrôle seul : rien n'est publié.")
            return
        if release is None:
            # « latest » reste la version commune des quatre plateformes.
            gh("release", "create", BRIDGE_TAG, "--repo", REPOSITORY, "--target", os.environ["GITHUB_SHA"],
               "--draft", "--latest=false", "--title", TITLE, "--notes", NOTES)
        # Un brouillon interrompu est repris avec les mêmes fichiers.
        gh("release", "upload", BRIDGE_TAG, str(apk), str(apk) + ".sha256", "--repo", REPOSITORY, "--clobber")
        wait_verified(apk_digest, draft=True)
        gh("release", "edit", BRIDGE_TAG, "--repo", REPOSITORY, "--draft=false", "--latest=false")
        wait_verified(apk_digest, draft=False)
    print(f"Relais TV publié : {BRIDGE_TAG}")


if __name__ == "__main__":
    main()
