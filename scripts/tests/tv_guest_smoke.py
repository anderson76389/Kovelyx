#!/usr/bin/env python3
"""Real Google TV D-pad smoke: signed-out installations cannot enter Kovelyx."""
from __future__ import annotations

import subprocess
import time
import xml.etree.ElementTree as ET
from pathlib import Path

PACKAGE = "com.kovelyx.tv.debug"

def adb(*args: str, timeout: int = 60) -> str:
    result = subprocess.run(["adb", *args], text=True, capture_output=True,
                            check=True, timeout=timeout)
    return result.stdout.strip()

def ui_dump(label: str) -> ET.Element:
    remote = f"/sdcard/kovelyx-{label}.xml"
    local = Path("/tmp") / f"kovelyx-{label}.xml"
    adb("shell", "uiautomator", "dump", remote, timeout=75)
    adb("pull", remote, str(local))
    return ET.parse(local).getroot()

def assert_login_required(root: ET.Element) -> None:
    nodes = list(root.iter("node"))
    texts = {(n.get("text", "")+" "+n.get("content-desc", "")).strip().lower() for n in nodes}
    forbidden = ("continue without account", "continuer sans compte",
                 "continuer en invité", "continuer comme invité",
                 "create account", "créer un compte", "sign in / create account")
    assert not any(term in text for text in texts for term in forbidden), "Accès invité ou inscription encore visible"
    assert any("email address" in text or "adresse e-mail" in text or
               "enter your email and password" in text or "saisissez votre e-mail" in text
               for text in texts), "Le formulaire d'authentification obligatoire est absent"
    assert any(text in ("sign in","se connecter","connexion") for text in texts), "Bouton de connexion absent"
    assert any(n.get("focused")=="true" for n in nodes), "Aucun élément accessible à la télécommande"

def alive() -> None:
    assert adb("shell", "pidof", PACKAGE), "Kovelyx TV arrêté ou planté"

def main() -> None:
    alive()
    assert_login_required(ui_dump("login"))
    # Navigate around the form, but never enter production credentials.
    for key in ("KEYCODE_DPAD_DOWN","KEYCODE_DPAD_RIGHT","KEYCODE_DPAD_UP","KEYCODE_DPAD_LEFT"):
        adb("shell","input","keyevent",key)
        time.sleep(0.5)
    assert_login_required(ui_dump("private-dpad"))
    # Back and reopening must not count as completing authentication.
    adb("shell","input","keyevent","KEYCODE_BACK")
    time.sleep(2)
    adb("shell","monkey","-p",PACKAGE,"-c","android.intent.category.LEANBACK_LAUNCHER","1")
    time.sleep(12)
    alive()
    assert_login_required(ui_dump("private-relaunch"))
    adb("shell","screencap","-p","/sdcard/kovelyx-private-relaunch.png")
    adb("pull","/sdcard/kovelyx-private-relaunch.png","/tmp/kovelyx-private-relaunch.png")
    print("PASS: login obligatoire après navigation et relance TV, aucun mode invité ni inscription.")

if __name__=="__main__":
    main()
