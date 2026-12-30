import hashlib,importlib.util,pathlib,unittest
import os
import tempfile
from unittest import mock
spec=importlib.util.spec_from_file_location('builder',pathlib.Path(__file__).with_name('build-official-account.py'))
m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)
# Entirely fabricated token shape for unit tests; never a usable key.
KEY='sb_publishable_'+'x'*31
URL='https://api.nuvio.tv'
def input_(url=URL,key=KEY,extra=''):
    raw=f'NUVIO_CLOUD_URL={url}\nNUVIO_CLOUD_PUBLISHABLE_KEY={key}\n{extra}'.encode()
    return raw,hashlib.sha1(f'blob {len(raw)}\0'.encode()+raw).hexdigest()
class Test(unittest.TestCase):
    def test_exact(self):self.assertEqual(m.extract(*input_()),(URL,KEY))
    def test_blob_mismatch(self):
        raw,pin=input_()
        with self.assertRaises(m.Refused):m.extract(raw+b'\n',pin)
    def test_origin(self):
        for url in [URL+'/',URL+'.example',URL+'?x=1',URL+':443','http://api.nuvio.tv','https://user@api.nuvio.tv']:
            with self.assertRaises(m.Refused):m.extract(*input_(url=url))
    def test_key(self):
        for key in ['sb_secret_'+'x'*36,KEY[:-1],KEY+'x',KEY[:-1]+'!',KEY+' ','Bearer '+KEY]:
            with self.assertRaises(m.Refused):m.extract(*input_(key=key))
    def test_duplicate(self):
        with self.assertRaises(m.Refused):m.extract(*input_(extra='NUVIO_CLOUD_URL='+URL))
    def test_unrelated_fields_not_interpreted(self):
        self.assertEqual(m.extract(*input_(extra='UNRELATED=fixture\nUNRELATED=ignored')),(URL,KEY))


class NativeBuild(unittest.TestCase):
    def setUp(self):
        self.root = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.target = self.root / "target"
        self.enterContext(mock.patch.object(m, "print"))
        self.receive = self.enterContext(mock.patch.object(m, "receive", return_value=(URL, KEY)))
        self.env = {
            "GITHUB_REPOSITORY": "haaihond/NuvioDesktop-rs", "GITHUB_REF": "refs/heads/main",
            "RUNNER_ENVIRONMENT": "github-hosted", "RUNNER_OS": "Linux", "RUNNER_ARCH": "X64",
            "TARGET": "x86_64-unknown-linux-gnu", "RUNNER_TEMP": str(self.root),
            "CARGO_TARGET_DIR": str(self.target),
        }

    def test_native_profiles(self):
        for platform, system, arch, triple in [
            ("linux", "Linux", "X64", "x86_64-unknown-linux-gnu"),
            ("darwin", "macOS", "ARM64", "aarch64-apple-darwin"),
            ("darwin", "macOS", "X64", "x86_64-apple-darwin"),
            ("win32", "Windows", "X64", "x86_64-pc-windows-msvc"),
        ]:
            for profile in ("dist", "release"):
                with self.subTest(system=system, arch=arch, profile=profile):
                    root = self.root / f"{system}-{arch}-{profile}"
                    root.mkdir()
                    target = root / "target"
                    env = dict(self.env, RUNNER_OS=system, RUNNER_ARCH=arch, TARGET=triple,
                               RUNNER_TEMP=str(root), CARGO_TARGET_DIR=str(target))
                    program = "nuvio-gpui.exe" if system == "Windows" else "nuvio-gpui"
                    binary = target / triple / profile / program

                    def build(command, *, env, check):
                        self.assertTrue(check)
                        self.assertEqual(command, ["cargo", "build", "--frozen", "--timings",
                                                  "--profile", profile, "--target", triple, "--bin", "nuvio-gpui"])
                        self.assertEqual(env["SUPABASE_URL"], URL)
                        self.assertEqual(env["SUPABASE_ANON_KEY"], KEY)
                        self.assertEqual(env["SUPABASE_FALLBACK_URL"], "")
                        binary.parent.mkdir(parents=True)
                        binary.write_bytes((URL + KEY).encode())

                    with (mock.patch.dict(os.environ, env, clear=True),
                          mock.patch.object(m.sys, "platform", platform),
                          mock.patch.object(m.subprocess, "run", build)):
                        m.main(profile)
                        self.assertNotIn("SUPABASE_ANON_KEY", os.environ)
                    if system == "Windows":
                        staged = root / "official-account-artifact" / "nuvio-gpui-account-enabled.exe"
                        self.assertEqual(staged.read_bytes(), binary.read_bytes())

    @mock.patch.object(m.sys, "platform", "linux")
    def test_refuse_before_fetch(self):
        for change in ({"RUNNER_OS": "Windows"}, {"RUNNER_ARCH": "ARM64"}, {"TARGET": "aarch64-apple-darwin"},
                       {"GITHUB_REPOSITORY": "other/repo"}, {"GITHUB_REF": "refs/heads/other"},
                       {"RUNNER_ENVIRONMENT": "self-hosted"}, {"SUPABASE_ANON_KEY": KEY},
                       {"CARGO_TARGET_DIR": str(self.root)}, {"CARGO_TARGET_DIR": "relative"}):
            with self.subTest(change=change), mock.patch.dict(os.environ, dict(self.env, **change), clear=True):
                with self.assertRaises(m.Refused):
                    m.main("dist")
        with self.assertRaises(m.Refused):
            m.main("debug")
        self.receive.assert_not_called()

    @mock.patch.object(m.sys, "platform", "linux")
    def test_missing_compiled_config(self):
        def build(*args, **kwargs):
            binary = self.target / self.env["TARGET"] / "dist" / "nuvio-gpui"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(URL.encode())

        with mock.patch.dict(os.environ, self.env, clear=True), mock.patch.object(m.subprocess, "run", build):
            with self.assertRaisesRegex(m.Refused, "compiled public client configuration"):
                m.main("dist")


if __name__=='__main__':unittest.main()
