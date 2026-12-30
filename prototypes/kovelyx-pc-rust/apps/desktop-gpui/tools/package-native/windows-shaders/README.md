# Offline export of pinned GPUI D3D11 shaders

The locked `gpui_renderer_d3d11 0.3.0` already defines this interface.
Its upstream build.rs compiles eight HLSL modules, each vertex and
fragment, with Windows SDK FXC using `vs_4_1` and `ps_4_1`. The release
branch uses `/O3`; a non-Windows debug Cargo check can instead create empty
placeholders. No placeholder yields a usable renderer. The two official
GPUI releases inspected previously publish a different HLSL digest.
This utility is a separate export and transfer check, not an alternate
provider, direct compiler recipe to replace Cargo, or an import/link tool.

## Producer: trusted Windows workstation

Use an already installed trusted Windows SDK and Python 3.13 or newer.
Do not download anything, accept an SDK license, or run an installer as
part of these steps. Confirm the chosen `fxc.exe` and its dependencies are
from the trusted Windows SDK installation (use your organization's
offline software verification if needed); compare its expected SHA-256
with that trusted local source. Hashing a random executable does not
make it trustworthy. Use only a trusted checkout, Cargo cache, and private,
operator-owned directories that other processes/users cannot modify.
The destination must be a new local child of an already private directory;
do not select a network path or directory junction.

Use a fresh private Cargo target directory so an earlier imported shader
cannot be reused. From the existing checkout run a normal native build with
the kit's exact FXC selected and any GPUI shader override removed. Example
PowerShell (substitute local known paths):

```powershell
$env:GPUI_FXC_PATH = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\fxc.exe'
Remove-Item Env:GPUI_SHADERS_DIR -ErrorAction SilentlyContinue
$env:CARGO_TARGET_DIR = 'C:\private\nuvio-fresh-windows-target'
cargo build --manifest-path apps/desktop-gpui/Cargo.toml --release --locked --offline --target x86_64-pc-windows-msvc
```

This assumes all dependencies and trusted targets/tools are already cached.
If Cargo cannot build offline, stop; don't substitute a different crate,
SDK, or shader artifact. Locate this build's unique
`x86_64-pc-windows-msvc\release\build\gpui_renderer_d3d11-<hash>\out`
directory. Explicitly select the correct crate source directory from the
actual Cargo cache; don't export from a generic directory of shaders.

```powershell
python gpui_shader_bundle.py export `
  --lock apps/desktop-gpui/Cargo.lock `
  --crate 'C:\path\to\cargo\registry\src\index.crates.io-...\gpui_renderer_d3d11-0.3.0' `
  --cargo-out 'C:\private\nuvio-fresh-windows-target\x86_64-pc-windows-msvc\release\build\gpui_renderer_d3d11-<hash>\out' `
  --fxc "$env:GPUI_FXC_PATH" --sdk-version 10.0.26100.0 `
  --fxc-sha256 '<trusted lower-case SHA-256>' --dest 'C:\private\gpui-shader-bundle'
```

The exporter verifies the locked registry checksum/version, exact
`.cargo_vcs_info.json` revision, HLSL and build.rs byte digest after
CRLF normalization, versioned SDK path layout, and selected compiler SHA.
The trusted SDK FXC is then invoked only for the 16 pinned entries, on
that exact checked HLSL and with the upstream release options, as a
**byte-for-byte cross-check** against the already-built OUT_DIR. It runs
each invocation without a shell in a private temp directory. This is
necessary because a structurally valid DXBC has no trustworthy
source/entry proof by itself. Foreign same-profile objects, altered or
empty outputs, a debug/optimization mismatch, or any mismatch in the
recompilation are rejected; stop and investigate rather than disabling
verification. The package is exactly 16 regular `.cso` files and
`manifest.json`; paths and executable contents are not exported.
Symlinks, directory/file reparse points, and hardlinked input files
are rejected. This is not a defense against concurrent adversarial
changes to a directory or trusted toolchain.

## Receiver: offline validation only

Obtain the manifest SHA-256 from the producer via a separately authenticated
channel, not from an untrusted bundle. Use Python 3.11+:

```sh
python3 gpui_shader_bundle.py verify --bundle /path/to/private/bundle \
  --manifest-sha256 '<producer manifest digest>'
```

The verifier requires exact file inventory, expected pin and recorded FXC
provenance, matching object digests, DXBC container sizes and chunk table
bounds, non-overlapping chunks, a single SHDR/SHEX token stream, correct
vertex/pixel SM 4.1 version, and consistent shader/instruction lengths.
The stable structural conventions can be checked against the public WineHQ
vkd3d source (`libs/vkd3d-shader/dxbc.c`, `tpf.c`); the exact 16 filenames,
profiles, and flags are from upstream GPUI's pinned `build.rs`. This parser
does not authenticate the DXBC checksum, prove shader semantics, or establish
FXC authorship by itself. Authorship relies on a trusted producer and the
manifest digest channel. Passing this command does not import, cross-link,
execute binaries, or test a graphics device. A separate authorized native
Windows graphics/runtime test remains required even if a future link passes.

## Verification so far

`PYTHONDONTWRITEBYTECODE=1 python3 -m unittest -v` passed on Linux.
Fixtures are synthetic parser/transfer bytes only: they check structural
failures, wrong stage/profile, placeholder, wrong source pin, altered
object and digest, extra object, symlink, and hardlink. They are not real
shader outputs and must never be used by a linker. No trusted FXC export,
16-object transfer, Windows link, or Windows runtime was verified here.
