"""The Linux packages of Kovelyx-Essai: one tree of files, as a Debian package, an RPM, an AppImage or for a Flatpak.

The app finds its engines beside itself, so all of it is in one folder and `/usr/bin` has a link to it.
Nothing is run here but the tools that write the packages: libraries are read, not loaded.
"""
from dataclasses import dataclass, field
import os
from pathlib import Path
import re
import shlex
import shutil
import struct
import subprocess

FOLDER = "usr/lib/kovelyx-essai"
DOCS = "usr/share/doc/kovelyx-essai"
ENGINES = {"libnuvio_engine.so": 0o644, "nuvio-usenet": 0o755}
SPEECH = {"libonnxruntime.so", "libsherpa-onnx-c-api.so"}
# Loaded while the app runs, so that no program lists them: the player, the graphics and the fonts.
LOADED = ("libmpv.so.2", "libvulkan.so.1", "libfontconfig.so.1")
GLIB = "libglib2.0-0t64 | libglib2.0-0"
# The Debian package of each library that the program or an engine may be linked with.
DEBIAN = {
    "libgio-2.0.so.0": GLIB, "libgobject-2.0.so.0": GLIB, "libglib-2.0.so.0": GLIB,
    "libc.so.6": None, "libm.so.6": None, "libdl.so.2": None, "libpthread.so.0": None,
    "librt.so.1": None, "ld-linux-x86-64.so.2": None, "ld-linux-aarch64.so.1": None,
    "libxcb.so.1": "libxcb1", "libxkbcommon.so.0": "libxkbcommon0",
    "libxkbcommon-x11.so.0": "libxkbcommon-x11-0", "libdbus-1.so.3": "libdbus-1-3",
    "libgcc_s.so.1": "libgcc-s1", "libstdc++.so.6": "libstdc++6",
    "libwayland-client.so.0": "libwayland-client0", "libfontconfig.so.1": "libfontconfig1",
    "libX11.so.6": "libx11-6", "libasound.so.2": "libasound2t64 | libasound2",
    "libvulkan.so.1": "libvulkan1", "libudev.so.1": "libudev1", "libmpv.so.2": "libmpv2",
}
# https://github.com/AppImageCommunity/pkg2appimage/blob/master/excludelist: what every desktop has, and what has to
# fit its kernel, its graphics driver or its display server.
OF_THE_SYSTEM = frozenset("""
    ld-linux-x86-64.so.2 ld-linux-aarch64.so.1 libanl.so.1 libc.so.6 libdl.so.2 libm.so.6 libmvec.so.1 libpthread.so.0
    libresolv.so.2 librt.so.1 libutil.so.1 libstdc++.so.6 libgcc_s.so.1
    libGL.so.1 libEGL.so.1 libGLdispatch.so.0 libGLX.so.0 libOpenGL.so.0 libdrm.so.2 libglapi.so.0 libgbm.so.1
    libxcb.so.1 libX11.so.6 libX11-xcb.so.1 libwayland-client.so.0 libasound.so.2 libfontconfig.so.1 libfreetype.so.6
    libharfbuzz.so.0 libexpat.so.1 libz.so.1
""".split())
# The system's own is used where there is one: these talk to its drivers and services. Without one, as in a small
# installation, the player would not start at all.
OF_THE_SYSTEM_IF_THERE = frozenset("""
    libva.so.2 libva-drm.so.2 libva-x11.so.2 libva-wayland.so.2 libvdpau.so.1 libvulkan.so.1 libOpenCL.so.1
    libjack.so.0 libpipewire-0.3.so.0 libudev.so.1 libsystemd.so.0 libdbus-1.so.3 libglib-2.0.so.0 libgobject-2.0.so.0
    libgio-2.0.so.0 libgmodule-2.0.so.0 libICE.so.6 libSM.so.6 libuuid.so.1 libusb-1.0.so.0 libcom_err.so.2
    libgpg-error.so.0 libfribidi.so.0 libgmp.so.10 libxcb-dri2.so.0 libxcb-dri3.so.0
""".split())


@dataclass
class Elf:
    arch: str
    interpreter: bool = False
    name: str | None = None
    needed: list = field(default_factory=list)
    folders: list = field(default_factory=list)
    # The symbol versions that each library has to have.
    versions: dict = field(default_factory=dict)


def read_elf(path):
    data = path.read_bytes()
    if data[:6] != b"\x7fELF\x02\x01" or len(data) < 64:
        raise ValueError(f"Linux expects a little-endian 64-bit ELF file: {path.name}")
    arch = {62: "amd64", 183: "arm64"}.get(struct.unpack_from("<H", data, 18)[0])
    if not arch:
        raise ValueError(f"Linux artifacts must target amd64 or arm64: {path.name}")
    elf = Elf(arch)
    try:
        programs, sections = struct.unpack_from("<QQ", data, 32)
        program_size, program_count, section_size, section_count = struct.unpack_from("<HHHH", data, 54)
        elf.interpreter = any(struct.unpack_from("<I", data, programs + i * program_size)[0] == 3
                              for i in range(program_count))
        table = [struct.unpack_from("<IIQQQQIIQQ", data, sections + i * section_size) for i in range(section_count)]

        def text(section, at):
            start = table[section][4] + at
            return data[start:data.index(b"\0", start)].decode("ascii")

        for _, kind, _, _, start, size, strings, count, _, _ in table:
            if kind == 6:
                for at in range(start, start + size, 16):
                    tag, value = struct.unpack_from("<qQ", data, at)
                    if tag == 0:
                        break
                    if tag == 1:
                        elf.needed.append(text(strings, value))
                    elif tag == 14:
                        elf.name = text(strings, value)
                    elif tag in (15, 29):
                        elf.folders = [folder for folder in text(strings, value).split(":") if folder]
            elif kind == 0x6FFFFFFE:
                at = start
                for _ in range(count):
                    _, wanted, library, first, following = struct.unpack_from("<HHIII", data, at)
                    entry, found = at + first, elf.versions.setdefault(text(strings, library), set())
                    for _ in range(wanted):
                        _, _, _, name, step = struct.unpack_from("<IHHII", data, entry)
                        found.add(text(strings, name))
                        entry += step
                    at += following
    except (struct.error, ValueError, IndexError, UnicodeDecodeError) as error:
        raise ValueError(f"Invalid ELF metadata in {path.name}: {error}") from None
    return elf


def newest(versions):
    """The highest of `GLIBC_2.34`, `GLIBC_2.39` and so on, for each family."""
    best = {}
    for version in versions:
        family, _, number = version.rpartition("_")
        if re.fullmatch(r"\d+(\.\d+)*", number):
            best[family] = max(best.get(family, ()), tuple(map(int, number.split("."))))
    return {family: ".".join(map(str, number)) for family, number in best.items()}


class Tree:
    """The files that every package installs, under `root`."""

    def __init__(self, tools, a, root, kind):
        self.root, self.kind, self.folder = root, kind, root / FOLDER
        self.id, self.version, self.name = tools.APP, tools.VERSION, tools.NAME
        self.write, self.put = tools.write, tools.put
        self.programs = []
        program = tools.artifact(a.binary)
        elf = read_elf(program)
        if not elf.interpreter:
            raise ValueError("Provide a dynamically linked GNU/Linux executable.")
        self.arch = elf.arch
        self.add(program, "kovelyx-essai", 0o755)
        for given in map(tools.artifact, a.engine):
            if given.name not in ENGINES:
                raise ValueError(f"Not an engine of the app: {given.name}")
            self.add(given, f"binaries/{given.name}", ENGINES[given.name])
        speech = [tools.artifact(given) for given in a.speech_runtime]
        if speech and {given.name for given in speech} != SPEECH:
            raise ValueError(f"Speech needs exactly {', '.join(sorted(SPEECH))}.")
        for given in speech:
            self.add(given, f"audiosync-runtime/{given.name}", 0o644)
        # Tells the app which file of a release is its own update.
        self.write(self.folder / "package", kind + "\n")
        link("../lib/kovelyx-essai/kovelyx-essai", root / "usr/bin/kovelyx-essai")
        self.put(tools.ICONS / "icon.png", root / f"usr/share/icons/hicolor/512x512/apps/{self.id}.png")
        self.put(tools.ROOT / "LICENSE", root / DOCS / "copyright")
        if a.licenses:
            self.licenses(a.licenses)
        self.describe(a, tools)

    def add(self, source, name, mode):
        elf = read_elf(source)
        if elf.arch != self.arch:
            raise ValueError(f"{source.name} is for {elf.arch} and the program for {self.arch}.")
        self.put(source, self.folder / name, mode)
        self.programs.append(elf)

    def licenses(self, folder):
        for source in sorted(folder.rglob("*")):
            if source.is_symlink():
                raise ValueError(f"Licenses cannot be links: {source.name}")
            if source.is_file():
                self.put(source, self.root / DOCS / "licenses" / source.relative_to(folder))

    def describe(self, a, tools):
        """The entries of the applications menu, and what a software center shows."""
        entries = self.root / "usr/share/applications"
        self.write(entries / f"{self.id}.desktop", (
            f"[Desktop Entry]\nType=Application\nName={self.name}\nComment=Browse and play media\n"
            f"Exec=kovelyx-essai %f\nIcon={self.id}\nStartupWMClass={self.id}\nTerminal=false\n"
            "Categories=AudioVideo;Video;Player;\nMimeType=video/mp4;video/x-matroska;video/webm;\n"
        ))
        if a.enable_protocol:
            self.write(entries / f"{self.id}.url.desktop", (
                f"[Desktop Entry]\nType=Application\nName={self.name} (link handler)\n"
                f"Exec=kovelyx-essai --open-uri %u\nIcon={self.id}\nNoDisplay=true\nTerminal=false\n"
                f"MimeType=x-scheme-handler/{tools.SCHEME};\n"
            ))
        for entry in sorted(entries.glob("*.desktop")):
            tools.run("desktop-file-validate", entry)
        about = (Path(__file__).with_name("metainfo.xml")).read_text(encoding="utf-8")
        about = about.replace("@ID@", self.id).replace("@VERSION@", self.version).replace("@DATE@", a.date)
        self.write(self.root / f"usr/share/metainfo/{self.id}.metainfo.xml", about)

    def linked(self):
        """The libraries that have to be there, each with the symbol versions it needs."""
        own = {name for program in self.programs for name in [program.name]} | SPEECH
        needed = {name: set() for name in LOADED}
        for program in self.programs:
            for name in program.needed:
                if name not in own:
                    needed.setdefault(name, set()).update(program.versions.get(name, ()))
        if unknown := needed.keys() - DEBIAN.keys():
            raise ValueError(f"Unmapped linked libraries: {', '.join(sorted(unknown))}")
        return needed

    def open_folders(self):
        """The private build directory may inherit umask 077. What is installed has to be readable."""
        for folder in (self.root, *self.root.rglob("*")):
            if folder.is_dir() and not folder.is_symlink():
                folder.chmod(0o755)

    def files(self):
        return sorted(path for path in self.root.rglob("*") if path.is_symlink() or path.is_file())


def link(target, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    os.symlink(target, path)


def deb(tools, a, stage, target):
    tree = Tree(tools, a, stage, "deb")
    needed = tree.linked()
    glibc = newest(set().union(*needed.values())).get("GLIBC")
    if not glibc:
        raise ValueError("Cannot determine the linked glibc ABI.")
    depends = {f"libc6 (>= {glibc})", *(DEBIAN[name] for name in needed if DEBIAN[name])}
    size = sum(path.stat().st_size for path in tree.files() if not path.is_symlink())
    tools.write(stage / "DEBIAN/control", (
        f"Package: kovelyx-essai\nVersion: {tree.version}\nSection: video\nPriority: optional\n"
        f"Architecture: {tree.arch}\nMaintainer: {a.maintainer}\nInstalled-Size: {(size + 1023) // 1024}\n"
        f"Depends: {', '.join(sorted(depends))}\nRecommends: mesa-vulkan-drivers, fonts-noto-color-emoji\n"
        "Description: Kovelyx-Essai native desktop frontend\n"
        " Browse your library and play media with the native Rust desktop client.\n"
    ))
    tree.open_folders()
    dest = target / f"kovelyx-essai_{tree.version}_{tree.arch}.deb"
    tools.run("dpkg-deb", "--root-owner-group", "--build", stage, dest)
    return dest


def rpm_requires(needed):
    """What Fedora, openSUSE and others say that a library provides, whatever they call its package."""
    found = []
    for name, versions in sorted(needed.items()):
        if name.startswith("ld-linux"):
            continue
        found.append(f"{name}()(64bit)")
        found += [f"{name}({family}_{number})(64bit)" for family, number in sorted(newest(versions).items())]
    return found


def rpm(tools, a, stage, target):
    root = stage / "tree"
    tree = Tree(tools, a, root, "rpm")
    arch = {"amd64": "x86_64", "arm64": "aarch64"}[tree.arch]
    dest = target / f"kovelyx-essai-{tree.version}.{arch}.rpm"
    tree.open_folders()
    listed = [f"/{path.relative_to(root).as_posix()}" for path in tree.files()]
    if unusual := [name for name in listed if not re.fullmatch(r"[A-Za-z0-9/._+-]+", name)]:
        raise ValueError(f"Unexpected file name for an RPM: {unusual[0]}")
    own = sorted({f"/{path.relative_to(root).as_posix()}" for base in (FOLDER, DOCS)
                  for path in (root / base, *(root / base).rglob("*")) if path.is_dir()})
    # A numbered beta comes before the version itself, which is what the tilde says.
    version = tree.version.replace("-", "~")
    requires = "".join(f"Requires: {name}\n" for name in rpm_requires(tree.linked()))
    tools.write(stage / "kovelyx-essai.spec", (
        # The program and the engines stay as they were built.
        "%global debug_package %{nil}\n%global __os_install_post %{nil}\n%global _build_id_links none\n"
        "%global _binary_payload w7.xzdio\n"
        f"Name: kovelyx-essai\nVersion: {version}\nRelease: 1\nSummary: Browse and play media\n"
        f"License: GPL-3.0-only\nURL: https://github.com/haaihond/NuvioDesktop-rs\nPackager: {a.maintainer}\n"
        f"AutoReqProv: no\n{requires}Recommends: mesa-vulkan-drivers, font(notocoloremoji)\n"
        "\n%description\nBrowse your library and play media with the native Rust desktop client.\n"
        "\n%install\nmkdir -p %{buildroot}\ncp -a %{nuvio_tree}/. %{buildroot}/\n"
        "\n%files\n%defattr(-,root,root,-)\n"
        + "".join(f"%dir {name}\n" for name in own) + "".join(f"{name}\n" for name in listed)
    ))
    tools.run("rpmbuild", "-bb", "--target", arch, "--define", f"_topdir {stage / 'rpmbuild'}",
              "--define", f"_rpmdir {target}", "--define", f"_rpmfilename {dest.name}",
              "--define", f"nuvio_tree {root}", stage / "kovelyx-essai.spec")
    return dest


def system_libraries(tools):
    """Where the loader of this computer finds each library, by its name."""
    found = {}
    for line in tools.output("/sbin/ldconfig", "-p").splitlines():
        if match := re.fullmatch(r"\s*(\S+) \((.*)\) => (/.+)", line):
            if "x86-64" in match[2]:
                found.setdefault(match[1], Path(match[3]))
    return found


def gather(starts, system):
    """All libraries that these files need, by name: where each is and what it needs itself."""
    found, missing = {}, set()
    waiting = [(path, read_elf(path)) for path in starts]
    while waiting:
        path, elf = waiting.pop()
        for name in elf.needed:
            if name in found:
                continue
            folders = [Path(folder.replace("$ORIGIN", str(path.parent)).replace("${ORIGIN}", str(path.parent)))
                       for folder in elf.folders]
            place = next((folder / name for folder in folders if (folder / name).is_file()), system.get(name))
            if place is None:
                missing.add(name)
                continue
            place = place.resolve()
            library = read_elf(place)
            found[name] = (place, library)
            waiting.append((place, library))
    if missing:
        raise ValueError(f"Libraries that are not on this computer: {', '.join(sorted(missing))}")
    return found


def sort_out(found):
    """Which libraries come along, and which only stand in for one that the system lacks."""
    # What the system's own libraries need is the system's as well: they do not fit an older copy of it.
    spare, waiting = set(), [name for name in found if name in OF_THE_SYSTEM | OF_THE_SYSTEM_IF_THERE]
    seen = set(waiting)
    while waiting:
        name = waiting.pop()
        if name not in OF_THE_SYSTEM:
            spare.add(name)
        for other in found[name][1].needed:
            if other in found and other not in seen:
                seen.add(other)
                waiting.append(other)
    return sorted(found.keys() - spare - OF_THE_SYSTEM), sorted(spare)


def notices(tools, tree, places):
    """The licenses of the libraries that come along, and which versions they are."""
    packages = set()
    for place in places:
        names = {str(place), str(place).removeprefix("/usr")}
        for name in sorted(names, key=len, reverse=True):
            try:
                owner = tools.output("dpkg-query", "--search", name)
            except subprocess.CalledProcessError:
                continue
            packages.add(owner.split(":", 1)[0])
            break
        else:
            raise ValueError(f"No package of this computer has {place}.")
    for package in sorted(packages):
        text = Path("/usr/share/doc") / package / "copyright"
        if not text.is_file():
            raise ValueError(f"The package {package} has no license text.")
        tree.put(text.resolve(), tree.root / DOCS / "libraries" / f"{package}.txt")
    listing = tools.output("dpkg-query", "--show", "--showformat",
                           "${Package} ${Version}, source ${source:Package} ${source:Version}\\n", *sorted(packages))
    release = Path("/etc/os-release").read_text(encoding="utf-8")
    system = re.search(r'^PRETTY_NAME="?([^"\n]+)', release, re.M)
    tree.write(tree.root / DOCS / "libraries/PACKAGES.txt",
               f"The libraries in this AppImage come from these packages of {system[1] if system else 'Linux'}:\n\n"
               + listing)


def appimage(tools, a, stage, target):
    if not (a.libmpv and a.appimagetool and a.appimage_runtime):
        raise ValueError("An AppImage needs --libmpv, --appimagetool and --appimage-runtime.")
    root = stage / "Kovelyx-Essai.AppDir"
    tree = Tree(tools, a, root, "appimage")
    if tree.arch != "amd64":
        raise ValueError("The AppImage is made for amd64 only.")
    tree.linked()
    system = system_libraries(tools)
    program, player = tree.folder / "kovelyx-essai", a.libmpv.resolve(strict=True)
    if read_elf(player).name != "libmpv.so.2":
        raise ValueError(f"Expected libmpv.so.2 and not {player.name}.")
    graphics = system.get("libvulkan.so.1")
    if graphics is None:
        raise ValueError("Libraries that are not on this computer: libvulkan.so.1")
    found = gather([program, player, graphics.resolve()], system)
    found["libmpv.so.2"] = (player, read_elf(player))
    found["libvulkan.so.1"] = (graphics.resolve(), read_elf(graphics.resolve()))
    bundled, spare = sort_out(found)
    # Each file says where it finds the others. A path for all of them would also change the programs that the app
    # starts, such as another player.
    for name in bundled:
        tree.put(found[name][0], tree.folder / name)
        tools.run("patchelf", "--set-rpath", "$ORIGIN", tree.folder / name)
    for name in spare:
        place = tree.folder / "spare" / name / name
        tree.put(found[name][0], place)
        tools.run("patchelf", "--set-rpath", "$ORIGIN/../..", place)
    tools.run("patchelf", "--set-rpath", "$ORIGIN", program)
    notices(tools, tree, [found[name][0] for name in bundled + spare])
    tree.put(Path(__file__).with_name("AppRun"), root / "AppRun", 0o755)
    shutil.copyfile(root / f"usr/share/applications/{tree.id}.desktop", root / f"{tree.id}.desktop")
    shutil.copyfile(root / f"usr/share/icons/hicolor/512x512/apps/{tree.id}.png", root / f"{tree.id}.png")
    link(f"{tree.id}.png", root / ".DirIcon")
    tree.open_folders()
    dest = target / f"Kovelyx-Essai-{tree.version}-x86_64.AppImage"
    command = [tools.artifact(a.appimagetool), "--appimage-extract-and-run", "--no-appstream",
               "--runtime-file", tools.artifact(a.appimage_runtime)]
    if a.update_information:
        command += ["--updateinformation", a.update_information]
    tools.run(*command, root, dest, cwd=target, env={**os.environ, "ARCH": "x86_64", "VERSION": tree.version})
    if a.update_information and not dest.with_name(dest.name + ".zsync").is_file():
        raise ValueError("The file for partial updates is missing. Is zsyncmake installed?")
    print(f"{len(bundled)} libraries come along, {len(spare)} only stand in: {shlex.join(spare)}")
    return dest


def tree(tools, a, stage, target):
    """The files alone, for a Flatpak: `flatpak/build.sh` puts them into one."""
    dest = target / "kovelyx-essai"
    made = Tree(tools, a, dest, "flatpak")
    made.linked()
    made.open_folders()
    return dest


FORMATS = {"deb": deb, "rpm": rpm, "appimage": appimage, "tree": tree}
