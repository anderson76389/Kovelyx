"""Une vraie TV 1.1.1378 : bannière du relais, téléchargement et installateur Android."""
import json
from pathlib import Path
import sys
import time
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
from tv_guest_smoke import PACKAGE, adb, ui_dump
from tv_update_banner import BUTTONS, assert_installed, capture, launch, shows_banner, texts

STRANDED, BRIDGE = "v1.1.1378", "tv-v1.1.1405"
OUTPUT = Path("/tmp/kovelyx-tv-bridge")


def github_quota():
    """L'émulateur sort par la même adresse que la machine, sans identification."""
    with urllib.request.urlopen("https://api.github.com/rate_limit", timeout=20) as response:
        return json.load(response)["resources"]["core"]["remaining"]


def focused_label(root):
    node = next((n for n in root.iter("node") if n.get("focused") == "true"), None)
    if node is None:
        return ""
    return " ".join(value for child in node.iter("node") for value in (child.get("text"), child.get("content-desc"))
                    if value).strip().casefold()


def press_download():
    """Les boutons Android TV n'obéissent qu'à la télécommande, pas au toucher."""
    banner = ("notes de version", "release notes", "fermer", "close")
    path = []
    for _ in range(20):
        label = focused_label(ui_dump("bridge-focus"))
        path.append(label)
        if label in BUTTONS:
            adb("shell", "input", "keyevent", "KEYCODE_DPAD_CENTER")
            print("PASS: « Télécharger » choisi à la télécommande", flush=True)
            return
        key = "UP" if label not in banner else "RIGHT" if label in banner[:2] else "LEFT"
        adb("shell", "input", "keyevent", "KEYCODE_DPAD_" + key)
        time.sleep(0.5)
    raise AssertionError(f"« Télécharger » inaccessible à la télécommande : {path}")


def main():
    OUTPUT.mkdir(exist_ok=True)
    adb("install", sys.argv[1], timeout=180)
    adb("shell", "appops", "set", PACKAGE, "REQUEST_INSTALL_PACKAGES", "allow")
    assert_installed(STRANDED)
    for attempt in range(3):
        quota = github_quota()
        print("Quota GitHub anonyme restant :", quota, flush=True)
        launch()
        for _ in range(6):
            root = ui_dump("bridge")
            if shows_banner(texts(root), BRIDGE):
                break
            time.sleep(4)
        capture(OUTPUT, f"banniere-{attempt}", root)
        print("Écran :", [label for label in texts(root) if label][:15], flush=True)
        if shows_banner(texts(root), BRIDGE):
            break
    else:
        print(adb("logcat", "-d", "-t", "400", "--pid", adb("shell", "pidof", PACKAGE)), flush=True)
        reason = " (quota GitHub de la machine épuisé, essai non concluant)" if quota == 0 else ""
        raise AssertionError(f"La TV {STRANDED} ne voit pas {BRIDGE}{reason}")
    print(f"PASS: la TV {STRANDED} affiche {BRIDGE}", flush=True)
    press_download()
    for step in range(60):
        time.sleep(5)
        resumed = [line.strip() for line in adb("shell", "dumpsys", "activity", "activities").splitlines()
                   if "ResumedActivity" in line]
        if any("packageinstaller" in line.casefold() for line in resumed):
            break
        if step % 6 == 0:
            print("Attente :", resumed[:1], texts(ui_dump("bridge-wait"))[:6], flush=True)
    else:
        capture(OUTPUT, "sans-installateur", ui_dump("bridge-fail"))
        raise AssertionError("Téléchargement ou ouverture de l'installateur Android impossible")
    adb("shell", "screencap", "-p", "/sdcard/installateur.png")
    adb("pull", "/sdcard/installateur.png", str(OUTPUT / "installateur.png"))
    print("PASS: APK téléchargé, vérifié, installateur Android ouvert", flush=True)


if __name__ == "__main__":
    main()
