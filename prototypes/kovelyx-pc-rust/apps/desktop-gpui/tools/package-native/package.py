#!/usr/bin/env python3
"""Build a local installer from explicit Kovelyx-Essai artifacts; never build or publish."""
import argparse
import datetime
import hashlib
import os
from pathlib import Path
import plistlib
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib

import linux_packages

ROOT = Path(__file__).resolve().parents[4]
ICONS = ROOT / "apps/desktop-gpui/assets/icons"
VERSION = tomllib.loads((ROOT / "apps/desktop-gpui/Cargo.toml").read_text())["package"]["version"]
APP = "io.github.anderson76389.KovelyxEssai"
SCHEME = "nuvio-gpui"
NAME = "Kovelyx-Essai"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, **kwargs)


def output(*args):
    return run(*args, capture_output=True).stdout


def artifact(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected an explicit regular artifact: {path}")
    return path.resolve()


def put(src, dst, mode=0o644):
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
    dst.chmod(mode)


def write(dst, content):
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_text(content, encoding="utf-8")
    dst.chmod(0o644)


def linux(a, stage, target):
    return linux_packages.FORMATS[a.format](sys.modules[__name__], a, stage, target)


def pe_machine(path, dll):
    with path.open("rb") as stream:
        h = stream.read(64)
        if len(h) != 64 or h[:2] != b"MZ":
            raise ValueError(f"Expected a PE executable or DLL: {path.name}")
        stream.seek(struct.unpack_from("<I", h, 60)[0])
        h = stream.read(24)
    if len(h) != 24 or h[:4] != b"PE\0\0":
        raise ValueError(f"Invalid PE header: {path.name}")
    machine = struct.unpack_from("<H", h, 4)[0]
    if bool(struct.unpack_from("<H", h, 22)[0] & 0x2000) != dll:
        raise ValueError(f"Unexpected PE artifact kind: {path.name}")
    return machine


# Inbox Windows 10/11 modules relevant to GPUI and ordinary media runtimes.
# An unrecognized name is not looked up on the build host or silently bundled.
WINDOWS_INBOX = frozenset("""
    advapi32 avicap32 avrt bcrypt bcryptprimitives cabinet cfgmgr32 clbcatq comctl32
    comdlg32 combase credui crypt32 cryptnet cryptui d2d1 d3d9 d3d11 d3d12
    d3dcompiler_47 dbghelp dcomp dnsapi dsound dwmapi dwrite dxcore dxgi
    gdi32 gdi32full hid icuuc imm32 iphlpapi kernel32 kernelbase ksuser mf
    mfplat mfreadwrite mmdevapi mpr msvcrt mswsock ncrypt netapi32
    normaliz ntdll ole32 oleacc oleaut32 opengl32 powrprof propsys psapi
    rasapi32 rpcrt4 secur32 setupapi shcore shell32 shlwapi sspicli
    uiautomationcore ucrtbase user32 userenv usp10 uxtheme version windowscodecs winhttp wininet winmm
    winspool wintrust wldap32 ws2_32 wsock32 wtsapi32
""".split())
# Loaded when they are first used, and only by what the app never asks for: VapourSynth scripts in libmpv.
OPTIONAL_DELAYED = frozenset({"vsscript.dll"})
WINDOWS_API_SET = re.compile(r"(?:api|ext)-ms-win-[a-z0-9-]+-l[0-9]+-[0-9]+-[0-9]+\.dll")
DLL_NAME = re.compile(r"[a-z0-9][a-z0-9._+-]{0,122}\.dll")


def windows_inbox_import(name):
    return (name == "winspool.drv" or name.removesuffix(".dll") in WINDOWS_INBOX
            or WINDOWS_API_SET.fullmatch(name) is not None)


def pe_imports(path):
    """Read PE32+ normal and RVA-based delay-load module names without loading any PE.

    Leaves out the delay-loaded ones that are optional."""
    with path.open("rb") as stream:
        file_size = path.stat().st_size

        def bad(detail):
            return ValueError(f"{path.name}: invalid PE import metadata ({detail})")

        def read(offset, length):
            if offset < 0 or length < 0 or offset + length > file_size:
                raise bad("file offset")
            stream.seek(offset)
            data = stream.read(length)
            if len(data) != length:
                raise bad("truncated file")
            return data

        def u32(data, offset):
            return struct.unpack_from("<I", data, offset)[0]

        dos = read(0, 64)
        if dos[:2] != b"MZ" or u32(dos, 60) < 64:
            raise bad("DOS header")
        pe_offset = u32(dos, 60)
        header = read(pe_offset, 24)
        if header[:4] != b"PE\0\0":
            raise bad("PE signature")
        sections = struct.unpack_from("<H", header, 6)[0]
        optional_size = struct.unpack_from("<H", header, 20)[0]
        if not (1 <= sections <= 96 and 112 <= optional_size <= 4096):
            raise bad("section or optional header size")
        optional = read(pe_offset + 24, optional_size)
        if optional[:2] != b"\x0b\x02":
            raise bad("not a PE32+ image")
        directories = u32(optional, 108)
        if directories > 16 or 112 + directories * 8 > optional_size:
            raise bad("data directory count")
        section_offset = pe_offset + 24 + optional_size
        size_of_headers = u32(optional, 60)
        if not section_offset + sections * 40 <= size_of_headers <= file_size:
            raise bad("header extent")
        section_data = read(section_offset, sections * 40)
        spans = []
        for idx in range(sections):
            _, start, raw_size, file_offset = struct.unpack_from("<IIII", section_data, idx * 40 + 8)
            if raw_size:
                if file_offset < size_of_headers or file_offset + raw_size > file_size or start + raw_size > 2**32:
                    raise bad("section raw bounds")
                spans.append((start, raw_size, file_offset))

        def mapped(rva, needed):
            matches = [(pos + rva - start, size - (rva - start)) for start, size, pos in spans
                       if start <= rva < start + size]
            if len(matches) != 1 or matches[0][1] < needed:
                raise bad("unbacked or ambiguous RVA")
            return matches[0]

        def dll_at(rva):
            offset, available = mapped(rva, 1)
            raw = read(offset, min(available, 128))
            name, marker, _ = raw.partition(b"\0")
            if not marker:
                raise bad("unterminated module name")
            name = name.decode("ascii", errors="replace").lower()
            if name != "winspool.drv" and DLL_NAME.fullmatch(name) is None:
                raise bad("module name is not a plain DLL basename")
            return name

        imports = set()
        # IMAGE_DIRECTORY_ENTRY_IMPORT and IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT.
        for index, stride, name_offset in ((1, 20, 12), (13, 32, 4)):
            if index >= directories:
                continue
            rva, size = struct.unpack_from("<II", optional, 112 + 8 * index)
            if not rva and not size:
                continue
            if not rva or not stride <= size <= 1024 * 1024:
                raise bad("descriptor directory extent")
            offset, _ = mapped(rva, size)
            table = read(offset, size)
            for i in range(0, min(len(table) // stride, 4096) * stride, stride):
                descriptor = table[i:i + stride]
                if not any(descriptor):
                    break
                if index == 13 and u32(descriptor, 0) != 1:
                    raise bad("unsupported delay import attributes (expected RVAs)")
                name = dll_at(u32(descriptor, name_offset))
                if index != 13 or name not in OPTIONAL_DELAYED:
                    imports.add(name)
            else:
                raise bad("descriptor terminator missing")
        return imports


def validate_windows_imports(binaries, runtime):
    """Every selected non-inbox import must be adjacent; never discover or copy extra DLLs."""
    provided = set(runtime)
    if inbox := sorted(name for name in provided if windows_inbox_import(name)):
        raise ValueError(f"Do not bundle Windows inbox/API-set DLL names: {', '.join(inbox)}")
    for image in [*binaries, *runtime.values()]:
        missing = sorted(name for name in pe_imports(image) if not windows_inbox_import(name) and name not in provided)
        if missing:
            raise ValueError(f"{image.name} requires unstaged Windows DLL(s): {', '.join(missing)}")


def windows_libraries(given, machine):
    """The selected DLLs by their lower-case names, all of the program's architecture."""
    found = {}
    for path in given:
        src = artifact(path)
        lower = src.name.lower()
        if DLL_NAME.fullmatch(lower) is None or lower in found or pe_machine(src, True) != machine:
            raise ValueError(f"Wrong-architecture, unsafe or duplicate DLL: {src.name}")
        found[lower] = src
    return found


def windows_engines(given, machine):
    """The torrent engine and the Usenet engine, which the app looks for in `binaries`."""
    kinds = {"nuvio_engine.dll": True, "nuvio-usenet.exe": False}
    found = {}
    for path in given:
        src = artifact(path)
        if src.name not in kinds or src.name in found or pe_machine(src, kinds[src.name]) != machine:
            raise ValueError(f"Not one of the app's engines, or for another architecture: {src.name}")
        found[src.name] = src
    return found


def licenses_tree(root):
    """The files of a folder of licenses, by their path in it."""
    if root.is_symlink() or not root.is_dir():
        raise ValueError(f"Expected a folder of licenses: {root}")
    found = {}
    for path in sorted(root.rglob("*")):
        if path.is_dir() and not path.is_symlink():
            continue
        inside = path.relative_to(root)
        if not all(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,99}", part) for part in inside.parts):
            raise ValueError(f"Unsafe name of a license: {inside.name}")
        found[inside.as_posix()] = artifact(path)
    return found


def plain_bitmap(width, height, color):
    """A bitmap of one color, 0xRRGGBB, for the side of the installer's last page."""
    row = color.to_bytes(3, "little") * width
    pixels = (row + bytes(-len(row) % 4)) * height
    info = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, 0, len(pixels), 2835, 2835, 0, 0)
    return struct.pack("<2sIHHI", b"BM", 14 + len(info) + len(pixels), 0, 0, 14 + len(info)) + info + pixels


def windows_payload_script(payload):
    """The lines that install and remove the files: each one is named, and no folder is removed with
    anything else in it."""
    folders = {}
    for name in payload:
        folder, _, _ = name.rpartition("/")
        folders.setdefault(folder.replace("/", "\\"), []).append(name.replace("/", "\\"))
    installs, removals = [], []
    for folder, files in folders.items():
        place = f"$INSTDIR\\{folder}" if folder else "$INSTDIR"
        installs.append(f'  SetOutPath "{place}"')
        installs += [f'  File "{path}"' for path in files]
        removals += [f'  Delete "$INSTDIR\\{path}"' for path in files]
    every = set()
    for folder in filter(None, folders):
        parts = folder.split("\\")
        every.update("\\".join(parts[:end]) for end in range(1, len(parts) + 1))
    deepest_first = sorted(every, key=lambda folder: (-folder.count("\\"), folder))
    removals += [f'  RMDir "$INSTDIR\\{folder}"' for folder in deepest_first]
    return "\n".join(installs), "\n".join(removals)


def windows_quit_first(label):
    """A running program keeps its file, also when it only waits next to the clock."""
    return f"""  IfFileExists "$INSTDIR\\Kovelyx-Essai.exe" 0 {label}_closed
  ClearErrors
  FileOpen $1 "$INSTDIR\\Kovelyx-Essai.exe" a
  IfErrors 0 {label}_free
  MessageBox MB_ICONSTOP "{NAME} is running. Quit it first, also from its icon next to the clock." /SD IDOK
  SetErrorLevel 3
  Abort
{label}_free:
  FileClose $1
{label}_closed:"""


def windows(a, stage, target):
    binary = artifact(a.binary)
    machine = pe_machine(binary, False)
    arch = {0x8664: "x64", 0xaa64: "arm64"}.get(machine)
    if not arch:
        raise ValueError("Windows artifacts must target x64 or arm64.")
    if not a.runtime or not a.runtime_license:
        raise ValueError("Explicit Windows libmpv DLL(s) and their runtime notices are required.")
    runtime = windows_libraries(a.runtime, machine)
    if len({"libmpv-2.dll", "mpv-2.dll"} & runtime.keys()) != 1:
        raise ValueError("Select exactly one adjacent libmpv-2.dll or mpv-2.dll.")
    speech = windows_libraries(a.speech_runtime, machine)
    engines = windows_engines(a.engine, machine)
    notices = artifact(a.runtime_license)
    # Check the explicit transitive closure before staging files or starting NSIS. Each folder has to
    # have what its own files need.
    validate_windows_imports([binary], runtime)
    validate_windows_imports(engines.values(), {})
    validate_windows_imports([], speech)
    payload = {"Kovelyx-Essai.exe": binary, "LICENSE.txt": ROOT / "LICENSE", "icon.ico": ICONS / "icon.ico"}
    payload.update(sorted(runtime.items()))
    payload["RuntimeNotices.txt"] = notices
    payload.update((f"binaries/{name}", src) for name, src in sorted(engines.items()))
    payload.update((f"audiosync-runtime/{name}", src) for name, src in sorted(speech.items()))
    if a.licenses:
        payload.update((f"licenses/{name}", src) for name, src in licenses_tree(a.licenses).items())
    for name, src in payload.items():
        put(src, stage / name, 0o755 if name.endswith(".exe") else 0o644)
    installs, removals = windows_payload_script(payload)
    size = sum(src.stat().st_size for src in payload.values()) // 1024
    runs = {"x64": "${RunningX64}", "arm64": "${IsNativeARM64}"}[arch]
    command = r'$\"$INSTDIR\Kovelyx-Essai.exe$\" --open-uri $\"%1$\"'
    sep = chr(92)
    uninstall_key = sep.join(("Software", "Microsoft", "Windows", "CurrentVersion", "Uninstall", APP))
    quote = '$' + sep + '"'
    uninstall_cmd = quote + '$INSTDIR' + sep + 'Uninstall.exe' + quote
    protocol = "" if not a.enable_protocol else f"""
Section /o "Handle {SCHEME} links" Protocol
  WriteRegStr HKCU "Software\\Classes\\{SCHEME}" "" "URL:Kovelyx-Essai"
  WriteRegStr HKCU "Software\\Classes\\{SCHEME}" "URL Protocol" ""
  WriteRegStr HKCU "Software\\Classes\\{SCHEME}\\DefaultIcon" "" "$INSTDIR\\icon.ico"
  WriteRegStr HKCU "Software\\Classes\\{SCHEME}\\shell\\open\\command" "" "{command}"
SectionEnd
"""
    protocol_cleanup = "" if not a.enable_protocol else f"""
  ReadRegStr $0 HKCU "Software\\Classes\\{SCHEME}\\shell\\open\\command" ""
  StrCmp $0 "{command}" 0 +2
  DeleteRegKey HKCU "Software\\Classes\\{SCHEME}"
"""
    # There is nothing to choose without it.
    choices = "!insertmacro MUI_PAGE_COMPONENTS\n" if a.enable_protocol else ""
    script = f'''Unicode true
SetCompressor /SOLID lzma
ManifestDPIAware true
!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh
Name "{NAME}"
OutFile "Kovelyx-Essai-Setup.exe"
BrandingText "{NAME} {VERSION}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\\Programs\\Kovelyx-Essai"
InstallDirRegKey HKCU "{uninstall_key}" "InstallLocation"
!define MUI_ICON "icon.ico"
!define MUI_UNICON "icon.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "side.bmp"
!insertmacro MUI_PAGE_DIRECTORY
{choices}!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\\Kovelyx-Essai.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
Function .onInit
  ${{If}} ${{AtLeastWin10}}
  ${{AndIf}} {runs}
    Return
  ${{EndIf}}
  MessageBox MB_ICONSTOP "{NAME} needs Windows 10 or later for {arch}." /SD IDOK
  Abort
FunctionEnd
Section "{NAME}" Core
  SectionIn RO
  IfFileExists "$INSTDIR{sep}*.*" 0 fresh
  ReadRegStr $0 HKCU "{uninstall_key}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 foreign
  IfFileExists "$INSTDIR\\Uninstall.exe" before
foreign:
  MessageBox MB_ICONSTOP "Choose a new folder. There is something else in this one." /SD IDOK
  SetErrorLevel 2
  Abort
before:
{windows_quit_first("core")}
  ; The version before takes its own files away. Settings are kept elsewhere.
  ExecWait '"$INSTDIR\\Uninstall.exe" /S _?=$INSTDIR'
  Delete "$INSTDIR\\Uninstall.exe"
fresh:
{installs}
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\\Uninstall.exe"
  WriteRegStr HKCU "{uninstall_key}" "DisplayName" "{NAME}"
  WriteRegStr HKCU "{uninstall_key}" "DisplayVersion" "{VERSION}"
  WriteRegStr HKCU "{uninstall_key}" "DisplayIcon" "$INSTDIR\\icon.ico"
  WriteRegStr HKCU "{uninstall_key}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "{uninstall_key}" "UninstallString" "{uninstall_cmd}"
  WriteRegStr HKCU "{uninstall_key}" "QuietUninstallString" "{uninstall_cmd} /S"
  WriteRegDWORD HKCU "{uninstall_key}" "EstimatedSize" {size}
  WriteRegDWORD HKCU "{uninstall_key}" "NoModify" 1
  WriteRegDWORD HKCU "{uninstall_key}" "NoRepair" 1
  CreateShortcut "$SMPROGRAMS\\Kovelyx-Essai.lnk" "$INSTDIR\\Kovelyx-Essai.exe" "" "$INSTDIR\\icon.ico"
SectionEnd
{protocol}
Section "Uninstall"
{windows_quit_first("gone")}
{protocol_cleanup}
  ReadRegStr $0 HKCU "{uninstall_key}" "InstallLocation"
  StrCmp $0 "$INSTDIR" 0 +3
  DeleteRegKey HKCU "{uninstall_key}"
  Delete "$SMPROGRAMS\\Kovelyx-Essai.lnk"
{removals}
  Delete "$INSTDIR\\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
'''
    (stage / "side.bmp").write_bytes(plain_bitmap(164, 314, 0x0D0D0D))
    write(stage / "installer.nsi", script)
    run(a.makensis, "installer.nsi", cwd=stage)
    dest = target / f"Kovelyx-Essai-{VERSION}-{arch}-Setup.exe"
    put(stage / "Kovelyx-Essai-Setup.exe", dest, 0o755)
    return dest


def validate_macho_links(path, names, exe_rpaths=(), dylib=False):
    """Require system paths or links resolved by our exact flat adjacent runtime layout."""
    commands = output("otool", "-l", path)
    rpaths = set(re.findall(r"^\s*cmd LC_RPATH\s*\n\s*cmdsize [0-9]+\s*\n\s*path (.*?) \(offset", commands, re.M))
    ids = set(output("otool", "-D", path).splitlines()[1:]) if dylib else set()
    for line in output("otool", "-L", path).splitlines():
        if " (compatibility version" not in line:
            continue
        dep = line.split(" (compatibility version", 1)[0].strip()
        if dep in ids or dep.startswith(("/System/Library/", "/usr/lib/")):
            continue
        prefix, _, base = dep.partition("/")
        if "/" not in base and base in names:
            if prefix in {"@loader_path", "@executable_path"}:
                continue
            if prefix == "@rpath" and (set(exe_rpaths) | rpaths) & {"@loader_path", "@executable_path"}:
                continue
        raise ValueError(f"{path.name} requires an unstaged or nonportable dylib: {dep}")
    return rpaths


MAC_ENGINES = {"libnuvio_engine.dylib": 0o644, "nuvio-usenet": 0o755}
MAC_SPEECH = {"libonnxruntime.dylib", "libsherpa-onnx-c-api.dylib"}


def mac(a, stage, target):
    if sys.platform != "darwin":
        raise ValueError("Build the app bundle and disk image on macOS with Apple tools.")
    binary = artifact(a.binary)
    arches = output("lipo", "-archs", binary).strip().split()
    if not arches or not set(arches) <= {"x86_64", "arm64"}:
        raise ValueError("Expected macOS x86_64, arm64, or universal Mach-O.")
    bundle = stage / f"{NAME}.app"
    contents = bundle / "Contents"
    put(binary, contents / "MacOS/Kovelyx-Essai", 0o755)
    put(ICONS / "icon.icns", contents / "Resources/Kovelyx-Essai.icns")
    put(ROOT / "LICENSE", contents / "Resources/LICENSE.txt")

    def add(given, folder, names, mode=0o644):
        src = artifact(given)
        if not re.fullmatch(r"[a-zA-Z0-9._+-]+", src.name) or src.name in names:
            raise ValueError(f"Invalid or duplicate Mach-O runtime name: {src.name}")
        if not set(arches) <= set(output("lipo", "-archs", src).split()):
            raise ValueError(f"Runtime does not cover every app architecture: {src.name}")
        put(src, folder / src.name, mode)
        names.add(src.name)

    # Runtime filenames are explicitly enumerated and adjacent to the program for its loader.
    names, engines, speech = set(), set(), set()
    for given in a.runtime:
        if given.suffix != ".dylib":
            raise ValueError(f"Invalid or duplicate Mach-O runtime name: {given.name}")
        add(given, contents / "MacOS", names)
    player = {"libmpv.2.dylib", "libmpv.dylib"} & names
    if names and not player:
        raise ValueError("Select a libmpv dylib as well as companion dylibs.")
    for given in a.engine:
        if given.name not in MAC_ENGINES:
            raise ValueError(f"Not an engine of the app: {given.name}")
        add(given, contents / "Resources/binaries", engines, MAC_ENGINES[given.name])
    for given in a.speech_runtime:
        add(given, contents / "MacOS/audiosync-runtime", speech)
    if speech and speech != MAC_SPEECH:
        raise ValueError(f"Speech needs exactly {', '.join(sorted(MAC_SPEECH))}.")
    if (names or engines or speech) and not a.runtime_license:
        raise ValueError("Supply the notices for the bundled runtime.")
    if a.runtime_license:
        put(artifact(a.runtime_license), contents / "Resources/RuntimeNotices.txt")
    if a.licenses:
        for name, src in licenses_tree(a.licenses).items():
            put(src, contents / "Resources/licenses" / name)
    # macOS uses a numeric marketing version and the bN suffix for beta builds.
    base, _, beta = VERSION.partition("-beta.")
    build = base + ("b" + beta if beta else "")
    info = {
        "CFBundleIdentifier": APP, "CFBundleName": NAME, "CFBundleDisplayName": NAME,
        "CFBundleExecutable": "Kovelyx-Essai", "CFBundleIconFile": "Kovelyx-Essai",
        "CFBundlePackageType": "APPL", "CFBundleShortVersionString": base,
        "CFBundleVersion": build, "NSHighResolutionCapable": True,
        # As the libraries of the player are built.
        "LSMinimumSystemVersion": "12.0",
    }
    if a.enable_protocol:
        info["CFBundleURLTypes"] = [{
            "CFBundleURLName": APP,
            "CFBundleTypeRole": "Viewer",
            "CFBundleURLSchemes": [SCHEME],
        }]
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    rpaths = set(validate_macho_links(contents / "MacOS/Kovelyx-Essai", names))
    # The loader also looks where the library that asked for another one looks.
    for lib in sorted(player) + sorted(names - player):
        found = validate_macho_links(contents / "MacOS" / lib, names, rpaths, dylib=True)
        if lib in player:
            rpaths |= set(found)
    for lib in sorted(engines):
        validate_macho_links(contents / "Resources/binaries" / lib, set(), dylib=lib.endswith(".dylib"))
    for lib in sorted(speech):
        validate_macho_links(contents / "MacOS/audiosync-runtime" / lib, speech, dylib=True)
    # A seal without an identity, so that macOS takes the app and its libraries as one. It reports a
    # downloaded bundle without any seal as damaged.
    run("codesign", "--force", "--sign", "-", "--timestamp=none", bundle)
    run("codesign", "--verify", "--deep", "--strict", bundle)
    if a.bundle_only:
        dest = target / bundle.name
        shutil.copytree(bundle, dest)
        return dest
    dest = target / f"Kovelyx-Essai-{VERSION}-{'universal' if len(arches)>1 else arches[0]}.dmg"
    # hdiutil can guess too small a size by itself. What is not used takes no room in the compressed image.
    size = sum(path.stat().st_size for path in stage.rglob("*") if path.is_file())
    run("hdiutil", "create", "-volname", NAME, "-srcfolder", stage, "-fs", "HFS+",
        "-size", f"{size * 5 // 4 // 2**20 + 32}m", "-format", "UDZO", dest)
    return dest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("linux", "windows", "macos"))
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path,
                        help="New directory for package output; must not already exist.")
    parser.add_argument("--maintainer", default="Local Kovelyx-Essai Build <local@invalid.example>")
    parser.add_argument("--runtime", action="append", type=Path, default=[])
    parser.add_argument("--runtime-license", type=Path)
    parser.add_argument("--engine", action="append", type=Path, default=[],
                        help="The torrent or the Usenet engine, for the folder binaries.")
    parser.add_argument("--speech-runtime", action="append", type=Path, default=[],
                        help="A library of sherpa-onnx, for the folder audiosync-runtime.")
    parser.add_argument("--licenses", type=Path,
                        help="A folder with the licenses of what is included.")
    parser.add_argument("--enable-protocol", action="store_true")
    parser.add_argument("--makensis", default="makensis")
    parser.add_argument("--bundle-only", action="store_true")
    parser.add_argument("--format", choices=tuple(linux_packages.FORMATS), default="deb",
                        help="Linux: what to make. A tree has the files alone, for flatpak/build.sh.")
    parser.add_argument("--libmpv", type=Path, help="AppImage: libmpv.so.2 of this computer.")
    parser.add_argument("--appimagetool", type=Path)
    parser.add_argument("--appimage-runtime", type=Path)
    parser.add_argument("--update-information", help="AppImage: where its partial updates are.")
    parser.add_argument("--date", default=built_on(), help="Linux: the day of this version, as YYYY-MM-DD.")
    a = parser.parse_args()
    try:
        if not re.fullmatch(r"[A-Za-z0-9 ._+@<>-]{1,125}", a.maintainer):
            raise ValueError("Invalid maintainer field.")
        if a.platform != "macos" and a.bundle_only:
            raise ValueError("--bundle-only is macOS-only.")
        if a.platform == "linux" and (a.runtime or a.runtime_license):
            raise ValueError("On Linux libmpv comes from the system, or with --libmpv into an AppImage.")
        if a.format != "appimage" and (a.libmpv or a.appimagetool or a.appimage_runtime or a.update_information):
            raise ValueError("--libmpv, --appimagetool, --appimage-runtime and --update-information are for an AppImage.")
        if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", a.date):
            raise ValueError("Expected a date as YYYY-MM-DD.")
        binary = artifact(a.binary)
        if a.output.exists() or a.output.is_symlink():
            raise ValueError("Output directory already exists.")
        parent = a.output.absolute().parent
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".nuvio-package-", dir=parent) as tmp:
            root = Path(tmp)
            stage, target = root / "stage", root / "result"
            stage.mkdir(mode=0o755)
            target.mkdir(mode=0o755)
            dest = {"linux": linux, "windows": windows, "macos": mac}[a.platform](a, stage, target)
            if dest.is_file():
                made = sorted(path for path in target.iterdir() if path.is_file())
                write(target / "SHA256SUMS", "".join(f"{sha256(path)}  {path.name}\n" for path in made))
            write(target / "input.sha256", f"{sha256(binary)}  nuvio-gpui (selected input)\n")
            if a.output.exists() or a.output.is_symlink():
                raise ValueError("Output directory appeared during packaging.")
            target.rename(a.output)
        print(a.output / dest.name)
    except (OSError, ValueError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"Packaging failed: {err}\n")


def built_on():
    """Today, or the day that a reproducible build names."""
    given = os.environ.get("SOURCE_DATE_EPOCH")
    moment = datetime.datetime.fromtimestamp(int(given), datetime.UTC) if given else datetime.datetime.now(datetime.UTC)
    return moment.date().isoformat()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


if __name__ == "__main__":
    main()
