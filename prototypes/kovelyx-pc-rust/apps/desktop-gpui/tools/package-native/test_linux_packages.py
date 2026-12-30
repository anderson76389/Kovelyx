"""Tests of the Linux packages without their tools: the ELF files are made up, and what would be run is looked at."""
import argparse
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as xml

import linux_packages as linux
import package as pkg


def elf(path, needed=(), versions=None, name=None, folders=None, program=False, machine=62):
    """An ELF file with nothing but what the packager reads."""
    strings = bytearray(b"\0")

    def text(value):
        strings.extend(value.encode() + b"\0")
        return len(strings) - len(value) - 1

    entries = [(1, text(library)) for library in needed]
    entries += [(14, text(name))] if name else []
    entries += [(29, text(folders))] if folders else []
    dynamic = b"".join(struct.pack("<qQ", *entry) for entry in [*entries, (0, 0)])
    wanted = b""
    versions = versions or {}
    for i, (library, found) in enumerate(versions.items()):
        rows = b"".join(struct.pack("<IHHII", 0, 0, 0, text(version), 16 if n + 1 < len(found) else 0)
                        for n, version in enumerate(found))
        step = 16 + len(rows) if i + 1 < len(versions) else 0
        wanted += struct.pack("<HHIII", 1, len(found), text(library), 16, step) + rows
    at = 64 + 56
    blocks, sections = [bytes(strings), dynamic, wanted], [struct.pack("<IIQQQQIIQQ", *[0] * 10)]
    for kind, block, count in ((3, blocks[0], 0), (6, blocks[1], 0), (0x6FFFFFFE, blocks[2], len(versions))):
        sections.append(struct.pack("<IIQQQQIIQQ", 0, kind, 0, 0, at, len(block), 1, count, 0, 0))
        at += len(block)
    header = b"\x7fELF\x02\x01\x01".ljust(16, b"\0") + struct.pack(
        "<HHIQQQIHHHHHH", 3, machine, 1, 0, 64, at, 0, 64, 56, 1, 64, len(sections), 0)
    segment = struct.pack("<IIQQQQQQ", 3 if program else 1, 0, 0, 0, 0, 0, 0, 0)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(header + segment + b"".join(blocks) + b"".join(sections))
    return path


def stand_in(target, path):
    """A link, or a note of it where links need a permission."""
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.symlink(target, path)
    except OSError:
        path.write_text(f"-> {target}")


class LinuxPackages(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.stage, self.target = self.base / "stage", self.base / "target"
        self.stage.mkdir()
        self.target.mkdir()
        (self.base / "licenses/engine").mkdir(parents=True)
        (self.base / "licenses/engine/MIT.txt").write_text("terms")
        glibc = {"libc.so.6": ["GLIBC_2.2.5", "GLIBC_2.39", "GLIBC_2.4", "GLIBC_ABI_DT_RELR"]}
        self.args = argparse.Namespace(
            binary=elf(self.base / "nuvio-gpui", ["libglib-2.0.so.0", "libgio-2.0.so.0", "libc.so.6"], glibc,
                       program=True),
            engine=[elf(self.base / "libnuvio_engine.so", ["libstdc++.so.6", "libc.so.6"],
                        {"libstdc++.so.6": ["GLIBCXX_3.4.30", "CXXABI_1.3.13", "GLIBCXX_3.4.9"]},
                        name="libnuvio_engine.so.0"),
                    elf(self.base / "nuvio-usenet", ["libc.so.6"], program=True)],
            speech_runtime=[elf(self.base / "libonnxruntime.so", ["libm.so.6"], name="libonnxruntime.so"),
                            elf(self.base / "libsherpa-onnx-c-api.so", ["libonnxruntime.so"], folders="$ORIGIN")],
            licenses=self.base / "licenses", maintainer="Test <test@example.org>", enable_protocol=False,
            date="2026-12-28", libmpv=None, appimagetool=None, appimage_runtime=None, update_information=None,
        )
        self.ran = []
        self.enterContext(patch.object(linux, "link", stand_in))
        self.enterContext(patch.object(pkg, "run", self.run_tool))

    def run_tool(self, *args, **_):
        self.ran.append([str(arg) for arg in args])

    def make(self, form):
        return linux.FORMATS[form](pkg, self.args, self.stage, self.target)

    def installed(self, root):
        return {path.relative_to(root).as_posix() for path in root.rglob("*") if path.is_symlink() or path.is_file()}

    def test_a_debian_package_has_the_engines_beside_the_program(self):
        self.args.enable_protocol = True
        dest = self.make("deb")
        self.assertEqual(dest.name, f"kovelyx-essai_{pkg.VERSION}_amd64.deb")
        self.assertEqual(self.installed(self.stage), {
            "DEBIAN/control", "usr/bin/kovelyx-essai",
            *(f"usr/lib/kovelyx-essai/{name}" for name in (
                "kovelyx-essai", "package", "binaries/libnuvio_engine.so", "binaries/nuvio-usenet",
                "audiosync-runtime/libonnxruntime.so", "audiosync-runtime/libsherpa-onnx-c-api.so")),
            "usr/share/doc/kovelyx-essai/copyright", "usr/share/doc/kovelyx-essai/licenses/engine/MIT.txt",
            f"usr/share/applications/{pkg.APP}.desktop", f"usr/share/applications/{pkg.APP}.url.desktop",
            f"usr/share/icons/hicolor/512x512/apps/{pkg.APP}.png", f"usr/share/metainfo/{pkg.APP}.metainfo.xml",
        })
        control = (self.stage / "DEBIAN/control").read_text()
        depends = next(line for line in control.splitlines() if line.startswith("Depends: "))
        self.assertEqual(depends, "Depends: " + ", ".join([
            "libc6 (>= 2.39)", "libfontconfig1", "libglib2.0-0t64 | libglib2.0-0", "libmpv2", "libstdc++6", "libvulkan1",
        ]))
        self.assertEqual((self.stage / "usr/lib/kovelyx-essai/package").read_text(), "deb\n")
        entry = (self.stage / f"usr/share/applications/{pkg.APP}.desktop").read_text()
        self.assertIn("\nExec=kovelyx-essai %f\n", entry)
        self.assertEqual([call[0] for call in self.ran], ["desktop-file-validate"] * 2 + ["dpkg-deb"])
        if os.name == "posix":
            folder = self.stage / "usr/lib/kovelyx-essai"
            self.assertEqual(folder.stat().st_mode & 0o777, 0o755)
            self.assertEqual((folder / "binaries/nuvio-usenet").stat().st_mode & 0o777, 0o755)
            self.assertEqual((folder / "binaries/libnuvio_engine.so").stat().st_mode & 0o777, 0o644)
            self.assertTrue((self.stage / "usr/bin/kovelyx-essai").samefile(folder / "kovelyx-essai"))

    def test_the_program_alone_makes_a_package_too(self):
        self.args.engine, self.args.speech_runtime, self.args.licenses = [], [], None
        self.make("deb")
        self.assertNotIn("libstdc++6", (self.stage / "DEBIAN/control").read_text())

    def test_an_rpm_asks_for_libraries_and_not_for_names_of_packages(self):
        dest = self.make("rpm")
        self.assertEqual(dest.name, f"kovelyx-essai-{pkg.VERSION}.x86_64.rpm")
        spec = (self.stage / "kovelyx-essai.spec").read_text()
        self.assertIn(f"\nVersion: {pkg.VERSION.replace('-', '~')}\n", spec)
        requires = [line.removeprefix("Requires: ") for line in spec.splitlines() if line.startswith("Requires: ")]
        self.assertEqual(requires, [
            "libc.so.6()(64bit)", "libc.so.6(GLIBC_2.39)(64bit)", "libfontconfig.so.1()(64bit)",
            "libgio-2.0.so.0()(64bit)", "libglib-2.0.so.0()(64bit)", "libm.so.6()(64bit)", "libmpv.so.2()(64bit)",
            "libstdc++.so.6()(64bit)", "libstdc++.so.6(CXXABI_1.3.13)(64bit)", "libstdc++.so.6(GLIBCXX_3.4.30)(64bit)",
            "libvulkan.so.1()(64bit)",
        ])
        files = spec.split("%files\n", 1)[1].splitlines()
        self.assertIn("/usr/lib/kovelyx-essai/binaries/nuvio-usenet", files)
        self.assertIn("%dir /usr/lib/kovelyx-essai/audiosync-runtime", files)
        self.assertNotIn("%dir /usr/share/applications", files)
        self.assertEqual(self.ran[-1][0], "rpmbuild")

    def test_a_flatpak_gets_the_files_alone(self):
        dest = self.make("tree")
        self.assertEqual((dest / "usr/lib/kovelyx-essai/package").read_text(), "flatpak\n")
        about = xml.parse(dest / f"usr/share/metainfo/{pkg.APP}.metainfo.xml").getroot()
        self.assertEqual(about.findtext("id"), pkg.APP)
        self.assertEqual(about.find("releases/release").attrib["version"], pkg.VERSION)
        self.assertNotIn("@", xml.tostring(about, encoding="unicode"))

    def test_only_what_belongs_to_the_app_is_taken(self):
        other = elf(self.base / "libother.so", ["libc.so.6"])
        for change, message in (
            ({"engine": [other]}, "Not an engine"),
            ({"speech_runtime": self.args.speech_runtime[:1]}, "Speech needs exactly"),
            ({"engine": [elf(self.base / "arm/nuvio-usenet", machine=183)]}, "is for arm64"),
            ({"binary": elf(self.base / "static")}, "dynamically linked"),
            ({"binary": elf(self.base / "odd", ["libodd.so.1"], program=True)}, "Unmapped linked libraries: libodd.so.1"),
        ):
            with self.subTest(message), patch.multiple(self.args, **change):
                with self.assertRaisesRegex(ValueError, message):
                    linux.deb(pkg, self.args, self.base / message.replace(" ", "-").split(":")[0], self.target)
        (self.base / "broken").write_bytes(self.args.binary.read_bytes()[:200])
        with self.assertRaisesRegex(ValueError, "Invalid ELF metadata"):
            linux.read_elf(self.base / "broken")

    def system(self):
        """A computer with a player, its decoders and the graphics driver's libraries."""
        lib = self.base / "system"
        made = {
            "libmpv.so.2": ["libavcodec.so.60", "libva.so.2", "libpulse.so.0", "libGL.so.1", "libc.so.6"],
            "libavcodec.so.60": ["libx264.so.164", "libzstd.so.1", "libva.so.2"],
            "libpulse.so.0": ["libpulsecommon-16.1.so"], "libx264.so.164": ["libm.so.6"], "libzstd.so.1": [],
            "libva.so.2": ["libdrm.so.2"], "libdrm.so.2": [], "libGL.so.1": [], "libvulkan.so.1": ["libzstd.so.1"],
            "libglib-2.0.so.0": ["libpcre2-8.so.0"], "libgio-2.0.so.0": ["libglib-2.0.so.0"], "libpcre2-8.so.0": [],
            "libstdc++.so.6": [], "libm.so.6": [], "libc.so.6": [],
        }
        private = {"libpulse.so.0": str(lib / "pulseaudio")} if os.name == "posix" else {}
        elf(lib / ("pulseaudio" if private else ".") / "libpulsecommon-16.1.so", ["libzstd.so.1"])
        found = {name: elf(lib / name, needed, name=name, folders=private.get(name)) for name, needed in made.items()}
        if not private:
            found["libpulsecommon-16.1.so"] = lib / "libpulsecommon-16.1.so"
        return found

    def test_an_appimage_brings_its_player_and_leaves_the_drivers_to_the_system(self):
        system = self.system()
        self.args.libmpv = system["libmpv.so.2"]
        self.args.appimagetool = elf(self.base / "appimagetool", program=True)
        self.args.appimage_runtime = elf(self.base / "appimage-runtime", program=True)
        with patch.object(linux, "system_libraries", lambda tools: system), patch.object(linux, "notices") as notices:
            dest = self.make("appimage")
        self.assertEqual(dest.name, f"Kovelyx-Essai-{pkg.VERSION}-x86_64.AppImage")
        root = self.stage / "Kovelyx-Essai.AppDir"
        folder = root / "usr/lib/kovelyx-essai"
        self.assertEqual({path.name for path in folder.glob("*.so*")}, {
            "libmpv.so.2", "libavcodec.so.60", "libpulse.so.0", "libpulsecommon-16.1.so", "libx264.so.164",
        })
        # What the system's own libraries need has to be the system's too.
        self.assertEqual({path.name for path in (folder / "spare").iterdir()}, {
            "libva.so.2", "libvulkan.so.1", "libzstd.so.1", "libglib-2.0.so.0", "libgio-2.0.so.0", "libpcre2-8.so.0",
        })
        self.assertTrue((folder / "spare/libva.so.2/libva.so.2").is_file())
        self.assertEqual(len(notices.call_args.args[2]), 11)
        self.assertTrue({"AppRun", f"{pkg.APP}.desktop", f"{pkg.APP}.png", ".DirIcon"} <= self.installed(root))
        paths = {Path(call[3]).name: call[2] for call in self.ran if call[0] == "patchelf"}
        self.assertEqual((paths["kovelyx-essai"], paths["libmpv.so.2"], paths["libva.so.2"]),
                         ("$ORIGIN", "$ORIGIN", "$ORIGIN/../.."))
        self.assertIn("--runtime-file", self.ran[-1])

    def test_an_appimage_is_not_made_without_a_library(self):
        system = self.system()
        del system["libx264.so.164"]
        with self.assertRaisesRegex(ValueError, "not on this computer: libx264.so.164"):
            linux.gather([system["libmpv.so.2"]], system)
        with self.assertRaisesRegex(ValueError, "needs --libmpv"):
            self.make("appimage")

    @unittest.skipUnless(os.name == "posix" and Path("/bin/sh").exists(), "needs a POSIX shell")
    def test_the_starter_adds_only_what_the_system_lacks(self):
        folder = self.base / "a folder/usr/lib/kovelyx-essai"
        for name in ("libc.so.6", "libnowhere.so.9"):
            (folder / "spare" / name).mkdir(parents=True)
        program = folder / "kovelyx-essai"
        program.write_text('#!/bin/sh\nprintf "%s|" "$LD_LIBRARY_PATH" "$@"\n')
        program.chmod(0o755)
        start = self.base / "a folder/AppRun"
        start.write_bytes(Path(linux.__file__).with_name("AppRun").read_bytes())
        start.chmod(0o755)
        env = {key: value for key, value in os.environ.items() if key != "LD_LIBRARY_PATH"}
        said = subprocess.run([start, "one two", "--x"], env=env, capture_output=True, text=True, check=True).stdout
        self.assertEqual(said, f"{folder}/spare/libnowhere.so.9|one two|--x|")
        env["LD_LIBRARY_PATH"] = "/mine"
        said = subprocess.run([start], env=env, capture_output=True, text=True, check=True).stdout
        self.assertEqual(said, f"/mine:{folder}/spare/libnowhere.so.9|")


if __name__ == "__main__":
    unittest.main()
