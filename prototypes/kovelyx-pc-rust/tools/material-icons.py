#!/usr/bin/env python3
"""Regenerate apps/desktop-gpui/assets/material-paths.tsv from the compiled Compose material icons.

Each icon the port draws is the `ImageVector` NuvioDesktop uses (`Icons.Default.*`,
`Icons.Rounded.*`, `Icons.AutoMirrored.*`). Their path data is rebuilt from the bytecode of
`org.jetbrains.compose.material:material-icons-core-desktop` and
`material-icons-extended-desktop` 1.7.3 (the version `compose.materialIconsExtended` resolves to):
`javap -c` lists the `PathBuilder` calls with their float arguments, which map one to one onto
SVG path commands.

Usage:
    python tools/material-icons.py --core-jar PATH --extended-jar PATH [--check]

`javap` is taken from JAVA_HOME, or PATH.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

OUTPUT = Path(__file__).resolve().parent.parent / "apps/desktop-gpui/assets/material-paths.tsv"
PACKAGE = "androidx/compose/material/icons/"

# (name in the port, class under PACKAGE without the `Kt` suffix, Compose source)
ICONS = [
 ("roundedStar","rounded/Star","Icons.Rounded.Star"),
 ("roundedStarOutline","rounded/StarOutline","Icons.Rounded.StarOutline"),
 ("search","rounded/Search","Icons.Rounded.Search"),
 ("tune","rounded/Tune","Icons.Rounded.Tune"),
 ("shuffle","rounded/Shuffle","Icons.Rounded.Shuffle"),
 ("person","filled/Person","Icons.Default.Person"),
 ("palette","filled/Palette","Icons.Default.Palette"),
 ("play","rounded/PlayArrow","Icons.Rounded.PlayArrow"),
 ("playArrow","filled/PlayArrow","Icons.Default.PlayArrow"),
 ("link","filled/Link","Icons.Default.Link"),
 ("settings","rounded/Settings","Icons.Rounded.Settings"),
 ("grid","filled/GridView","Icons.Default.GridView"),
 ("roundedCorner","filled/RoundedCorner","Icons.Default.RoundedCorner"),
 ("extension","filled/Extension","Icons.Default.Extension"),
 ("explore","filled/Explore","Icons.Default.Explore"),
 ("smartDisplay","filled/SmartDisplay","Icons.Default.SmartDisplay"),
 ("playlistPlay","automirrored/filled/PlaylistPlay","Icons.AutoMirrored.Filled.PlaylistPlay"),
 ("playlistAdd","automirrored/filled/PlaylistAdd","Icons.AutoMirrored.Filled.PlaylistAdd"),
 ("queuePlayNext","filled/QueuePlayNext","Icons.Default.QueuePlayNext"),
 ("fastForward","filled/FastForward","Icons.Default.FastForward"),
 ("layers","filled/Layers","Icons.Default.Layers"),
 ("volumeUp","automirrored/filled/VolumeUp","Icons.AutoMirrored.Filled.VolumeUp"),
 ("subtitles","filled/Subtitles","Icons.Default.Subtitles"),
 ("videoSettings","filled/VideoSettings","Icons.Default.VideoSettings"),
 ("networkCheck","filled/NetworkCheck","Icons.Default.NetworkCheck"),
 ("hub","filled/Hub","Icons.Default.Hub"),
 ("build","filled/Build","Icons.Default.Build"),
 ("info","filled/Info","Icons.Default.Info"),
 ("movie","rounded/Movie","Icons.Rounded.Movie"),
 ("favorite","filled/Favorite","Icons.Default.Favorite"),
 ("notifications","rounded/Notifications","Icons.Rounded.Notifications"),
 ("sync","filled/Sync","Icons.Default.Sync"),
 ("dns","filled/Dns","Icons.Default.Dns"),
 ("power","filled/Power","Icons.Default.Power"),
 ("dashboard","filled/Dashboard","Icons.Default.Dashboard"),
 ("history","filled/History","Icons.Default.History"),
 ("style","filled/Style","Icons.Default.Style"),
 ("viewList","automirrored/filled/ViewList","Icons.AutoMirrored.Filled.ViewList"),
 ("description","filled/Description","Icons.Default.Description"),
 ("arrowBack","automirrored/rounded/ArrowBack","Icons.AutoMirrored.Rounded.ArrowBack"),
 ("arrowForward","automirrored/rounded/ArrowForward","Icons.AutoMirrored.Rounded.ArrowForward"),
 ("fullscreen","rounded/Fullscreen","Icons.Rounded.Fullscreen"),
 ("fullscreenExit","rounded/FullscreenExit","Icons.Rounded.FullscreenExit"),
 ("roundedClose","rounded/Close","Icons.Rounded.Close"),
 ("check","filled/Check","Icons.Default.Check"),
 ("roundedCheck","rounded/Check","Icons.Rounded.Check"),
 ("edit","filled/Edit","Icons.Default.Edit"),
 ("refresh","rounded/Refresh","Icons.Rounded.Refresh"),
 ("searchOff","rounded/SearchOff","Icons.Rounded.SearchOff"),
 ("delete","rounded/Delete","Icons.Rounded.Delete"),
 ("replay","filled/Replay","Icons.Default.Replay"),
 ("add","filled/Add","Icons.Default.Add"),
 ("deleteOutline","filled/DeleteOutline","Icons.Default.DeleteOutline"),
 ("checkCircle","filled/CheckCircle","Icons.Default.CheckCircle"),
 ("checkCircleOutline","filled/CheckCircleOutline","Icons.Default.CheckCircleOutline"),
 ("doneAll","filled/DoneAll","Icons.Default.DoneAll"),
 ("playlistAddCheckCircle","filled/PlaylistAddCheckCircle","Icons.Default.PlaylistAddCheckCircle"),
 ("roundedExtension","rounded/Extension","Icons.Rounded.Extension"),
 ("dragHandle","rounded/Menu","Icons.Rounded.Menu"),
 ("email","rounded/Email","Icons.Rounded.Email"),
 ("lock","rounded/Lock","Icons.Rounded.Lock"),
 ("policy","rounded/Policy","Icons.Rounded.Policy"),
 ("moreVert","rounded/MoreVert","Icons.Rounded.MoreVert"),
 ("visibility","rounded/Visibility","Icons.Rounded.Visibility"),
 ("visibilityOff","rounded/VisibilityOff","Icons.Rounded.VisibilityOff"),
 ("roundedAdd","rounded/Add","Icons.Rounded.Add"),
 ("roundedEdit","rounded/Edit","Icons.Rounded.Edit"),
 ("roundedPerson","rounded/Person","Icons.Rounded.Person"),
 ("people","filled/People","Icons.Default.People"),
 ("backspace","automirrored/rounded/Backspace","Icons.AutoMirrored.Rounded.Backspace"),
 ("roundedVolumeOff","automirrored/rounded/VolumeOff","Icons.AutoMirrored.Rounded.VolumeOff"),
 ("roundedVolumeUp","automirrored/rounded/VolumeUp","Icons.AutoMirrored.Rounded.VolumeUp"),
 ("roundedCheckCircle","rounded/CheckCircle","Icons.Rounded.CheckCircle"),
 ("calendarMonth","rounded/CalendarMonth","Icons.Rounded.CalendarMonth"),
 ("viewAgenda","rounded/ViewAgenda","Icons.Rounded.ViewAgenda"),
 ("chevronLeft","rounded/ChevronLeft","Icons.Rounded.ChevronLeft"),
 ("chevronRight","rounded/ChevronRight","Icons.Rounded.ChevronRight"),
 ("contentCopy","rounded/ContentCopy","Icons.Rounded.ContentCopy"),
 ("contentPaste","rounded/ContentPaste","Icons.Rounded.ContentPaste"),
 ("chatBubbleOutline","rounded/ChatBubbleOutline","Icons.Rounded.ChatBubbleOutline"),
 ("arrowUpward","rounded/ArrowUpward","Icons.Rounded.ArrowUpward"),
 ("arrowDownward","rounded/ArrowDownward","Icons.Rounded.ArrowDownward"),
 ("groups","rounded/Groups","Icons.Rounded.Groups"),
 ("linkOff","rounded/LinkOff","Icons.Rounded.LinkOff"),
 ("download","rounded/Download","Icons.Rounded.Download"),
 ("folder","rounded/Folder","Icons.Rounded.Folder"),
 ("pause","rounded/Pause","Icons.Rounded.Pause"),
 ("roundedDns","rounded/Dns","Icons.Rounded.Dns"),
 ("roundedTravelExplore","rounded/TravelExplore","Icons.Rounded.TravelExplore"),
 ("roundedSwapVert","rounded/SwapVert","Icons.Rounded.SwapVert"),
("keyboardArrowRight","automirrored/rounded/KeyboardArrowRight","Icons.AutoMirrored.Rounded.KeyboardArrowRight"),
("keyboardArrowDown","rounded/KeyboardArrowDown","Icons.Rounded.KeyboardArrowDown"),
("keyboardArrowUp","rounded/KeyboardArrowUp","Icons.Rounded.KeyboardArrowUp"),
("bolt","rounded/Bolt","Icons.Rounded.Bolt"),
("listAlt","automirrored/rounded/ListAlt","Icons.AutoMirrored.Rounded.ListAlt"),
("public","rounded/Public","Icons.Rounded.Public"),
("roundedDeleteOutline","rounded/DeleteOutline","Icons.Rounded.DeleteOutline"),
]

COMMANDS = {
    "moveTo": "M", "moveToRelative": "m", "lineTo": "L", "lineToRelative": "l",
    "horizontalLineTo": "H", "horizontalLineToRelative": "h",
    "verticalLineTo": "V", "verticalLineToRelative": "v",
    "curveTo": "C", "curveToRelative": "c",
    "reflectiveCurveTo": "S", "reflectiveCurveToRelative": "s",
    "quadTo": "Q", "quadToRelative": "q",
    "reflectiveQuadTo": "T", "reflectiveQuadToRelative": "t",
    "arcTo": "A", "arcToRelative": "a", "close": "z",
}


def javap_path() -> str:
    home = os.environ.get("JAVA_HOME")
    if home:
        candidate = Path(home) / "bin" / ("javap.exe" if os.name == "nt" else "javap")
        if candidate.exists():
            return str(candidate)
    found = shutil.which("javap")
    if not found:
        sys.exit("javap not found: set JAVA_HOME or put a JDK on PATH")
    return found


def number(value: float) -> str:
    text = repr(float(value))
    if text.endswith(".0"):
        text = text[:-2]
    if text.startswith("0."):
        text = text[1:]
    elif text.startswith("-0."):
        text = "-" + text[2:]
    return text


def decode(javap: str, class_file: Path) -> tuple[str, bool]:
    """Returns the SVG path data and whether the path fills even-odd."""
    listing = subprocess.run(
        [javap, "-c", "-p", str(class_file)], capture_output=True, text=True, check=True
    ).stdout
    even_odd = "getEvenOdd" in listing
    stack: list[float] = []
    paths: list[list[str]] = []
    current: list[str] | None = None
    for line in listing.splitlines():
        if 'PathBuilder."<init>"' in line:
            current = []
            paths.append(current)
            stack = []
            continue
        match = re.search(r"//\s*float\s+(\S+)f", line)
        if match and "ldc" in line:
            stack.append(float(match.group(1)))
            continue
        match = re.search(r"\b[fi]const_(\d)\b", line)
        if match:
            stack.append(float(match.group(1)))
            continue
        if re.search(r"\baload", line):
            stack = []
            continue
        match = re.search(r"PathBuilder\.(\w+):\(([^)]*)\)", line)
        if match and current is not None and match.group(1) in COMMANDS:
            signature = match.group(2)
            args = stack[-len(signature):] if signature else []
            stack = []
            letter = COMMANDS[match.group(1)]
            if letter == "z":
                current.append("z")
                continue
            parts = [str(int(a)) if kind == "Z" else number(a) for a, kind in zip(args, signature)]
            current.append(letter + " ".join(parts))
    return "".join("".join(path) for path in paths), even_odd


def render(entries: list[tuple[str, str, str, bool]]) -> str:
    lines = ["# Material icon paths. Generated by tools/material-icons.py from Compose 1.7.3."]
    for name, _, data, even_odd in entries:
        rule = "evenodd" if even_odd else "nonzero"
        lines.append(f"{name}\t{rule}\t{data}")
    return "\n".join(lines) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--core-jar", required=True, type=Path)
    parser.add_argument("--extended-jar", required=True, type=Path)
    parser.add_argument("--check", action="store_true", help="fail if material-paths.tsv is out of date")
    options = parser.parse_args()
    javap = javap_path()
    entries = []
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        for jar in (options.core_jar, options.extended_jar):
            with zipfile.ZipFile(jar) as archive:
                for name, cls, _ in ICONS:
                    member = f"{PACKAGE}{cls}Kt.class"
                    if member in archive.namelist() and not (root / member).exists():
                        archive.extract(member, root)
        for name, cls, source in ICONS:
            class_file = root / f"{PACKAGE}{cls}Kt.class"
            if not class_file.exists():
                sys.exit(f"{cls} is in neither jar")
            data, even_odd = decode(javap, class_file)
            entries.append((name, source, data, even_odd))
    text = render(entries)
    if options.check:
        if OUTPUT.read_text(encoding="utf-8") != text:
            sys.exit("material-paths.tsv is out of date")
        return
    OUTPUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {len(entries)} icons to {OUTPUT}")


if __name__ == "__main__":
    main()
