"""These invented bytes test structure only. Never export or use them as shaders."""
import json
from pathlib import Path
import struct
import tempfile
from types import SimpleNamespace
import unittest

import gpui_shader_bundle as tool


def container(*chunks):
    offset = 32 + 4 * len(chunks)
    offsets, body = [], b""
    for tag, payload in chunks:
        offsets.append(offset + len(body))
        body += struct.pack("<4sI", tag, len(payload)) + payload
        body += b"\0" * (-len(body) % 4)
    header = struct.pack("<4s16sIII", b"DXBC", b"!" * 16, 1, offset + len(body), len(chunks))
    return header + struct.pack(f"<{len(chunks)}I", *offsets) + body


def tokens(kind, instructions=(0x0100003e,), version=0x41, count=None):
    return struct.pack(f"<{2 + len(instructions)}I", kind << 16 | version,
                       count if count is not None else 2 + len(instructions), *instructions)


def change(blob, offset, value):
    out = bytearray(blob)
    struct.pack_into("<I", out, offset, value)
    return bytes(out)


class ShaderStructure(unittest.TestCase):
    def test_vertex_pixel_and_metadata_chunks(self):
        for kind in (0, 1):
            synthetic = container((b"RDEF", b"metadata"), (b"SHDR", tokens(kind)))
            self.assertEqual(tool.parse_dxbc(synthetic, kind)["chunk_tags"], ["RDEF", "SHDR"])
        custom = container((b"SHEX", tokens(0, (0x0035, 3, 0xAA, 0x0100003E))))
        self.assertEqual(tool.parse_dxbc(custom, 0)["shader_chunk"], "SHEX")

    def test_rejects_placeholder_foreign_profile_and_bad_payload(self):
        bad = [
            b"", b"MZ" * 50,
            container((b"SHDR", tokens(1))),
            container((b"SHDR", tokens(0, version=0x50))),
            container((b"DXIL", b"blob"), (b"SHDR", tokens(0))),
            container((b"RDEF", b"only metadata")),
            container((b"SHDR", tokens(0)), (b"SHEX", tokens(0))),
            container((b"SHDR", tokens(0, count=10))),
            container((b"SHDR", tokens(0, instructions=(0,)))),
            container((b"SHDR", tokens(0, instructions=(0x0035,)))),
            container((b"SHDR", tokens(0, instructions=(0x0035, 1)))),
            container((b"SHDR", tokens(0, instructions=(0x0300003E,)))),
        ]
        for i, blob in enumerate(bad):
            with self.subTest(case=i), self.assertRaises(ValueError):
                tool.parse_dxbc(blob, 0)

    def test_rejects_bad_container_bounds(self):
        good = container((b"RDEF", b"data"), (b"SHDR", tokens(0)))
        self.assertEqual(len(good), 72)
        for blob in (good[:-1], change(good, 20, 2), change(good, 24, 99),
                     change(good, 28, 0xffffffff), change(good, 32, 28),
                     change(good, 32, 41), change(good, 36, 40),
                     change(good, 44, 13), change(good, 44, 0xffffffff)):
            with self.subTest(blob=blob.hex()), self.assertRaises(ValueError):
                tool.parse_dxbc(blob, 0)


class TransferStructure(unittest.TestCase):
    def write_synthetic_bundle(self, directory):
        objects = {}
        for name, (_, _, kind) in tool.STAGES.items():
            body = container((b"SHDR", tokens(kind)))
            (directory / name).write_bytes(body)
            objects[name] = tool.object_info(name, body)
        manifest = dict(schema=1, pin=tool.PIN, hlsl_raw_sha256=tool.HLSL_SHA, objects=objects,
                        compiler=dict(name="fxc.exe", sdk_version="10.0.12345.0", host_arch="x64",
                                      sha256="f"*64, optimization="/O3", byte_exact_recompile=True,
                                      provenance="operator-verified Windows SDK FXC"))
        body = json.dumps(manifest).encode()
        (directory/tool.MANIFEST).write_bytes(body)
        return SimpleNamespace(bundle=directory, manifest_sha256=tool.digest(body))

    def test_transfer_checks_require_expected_digest_and_exact_objects(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            args = self.write_synthetic_bundle(path)
            tool.verify(args)
            with self.assertRaisesRegex(ValueError, "Manifest digest"):
                tool.verify(SimpleNamespace(bundle=path, manifest_sha256="b"*64))
            extra = path/"foreign_vs.cso"
            extra.write_bytes(b"foreign")
            with self.assertRaisesRegex(ValueError, "exactly"):
                tool.verify(args)
            extra.unlink()
            shader = path/"quad_vs.cso"
            shader.write_bytes(container((b"SHEX", tokens(1))))
            with self.assertRaisesRegex(ValueError, "producer manifest"):
                tool.verify(args)

    @unittest.skipIf(tool.os.name == "nt", "symlink creation may need Windows approval")
    def test_transfer_rejects_symlink_and_hardlink(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            root = path/"bundle"
            root.mkdir()
            args = self.write_synthetic_bundle(root)
            shader = root/"quad_vs.cso"
            external = path/"regular-file"
            shader.rename(external)
            shader.symlink_to(external)
            with self.assertRaisesRegex(ValueError, "regular non-reparse"):
                tool.verify(args)
            shader.unlink()
            tool.os.link(external, shader)
            with self.assertRaisesRegex(ValueError, "hardlinked"):
                tool.verify(args)

    def test_export_rejects_unpinned_hlsl_before_execution(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            (path/"src").mkdir()
            (path/"src/shaders.hlsl").write_text("different HLSL")
            (path/"build.rs").write_text("different build")
            (path/".cargo_vcs_info.json").write_text(json.dumps({"git":{"sha1":tool.REV}}))
            lock = path/"Cargo.lock"
            lock.write_text(f'''[[package]]
name = "gpui_renderer_d3d11"
version = "0.3.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{tool.CRATE_SHA}"
''')
            with self.assertRaisesRegex(ValueError, "differs from locked"):
                tool.pinned_source(lock, path)


if __name__ == "__main__":
    unittest.main()
