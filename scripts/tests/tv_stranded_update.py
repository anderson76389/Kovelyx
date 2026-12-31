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


def press_download(root):
    parents = {child: node for node in root.iter() for child in node}
    node = next(n for n in root.iter("node") if n.get("text", "").strip().casefold() in BUTTONS)
    while node.get("clickable") != "true" and node in parents:
        node = parents[node]
    left, top, right, bottom = map(int, node.get("bounds").strip("[]").replace("][", ",").split(","))
    adb("shell", "input", "tap", str((left + right) // 2), str((top + bottom) // 2))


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
    press_download(root)
    for _ in range(60):
        time.sleep(5)
        if "packageinstaller" in adb("shell", "dumpsys", "activity", "activities").split("ResumedActivity", 1)[-1][:300]:
            break
    else:
        capture(OUTPUT, "sans-installateur", ui_dump("bridge-fail"))
        raise AssertionError("Téléchargement ou ouverture de l'installateur Android impossible")
    adb("shell", "screencap", "-p", "/sdcard/installateur.png")
    adb("pull", "/sdcard/installateur.png", str(OUTPUT / "installateur.png"))
    print("PASS: APK téléchargé, vérifié, installateur Android ouvert", flush=True)


if __name__ == "__main__":
    main()
