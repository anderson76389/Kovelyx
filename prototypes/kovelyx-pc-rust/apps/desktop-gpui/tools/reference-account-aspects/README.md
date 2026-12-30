# Official 0.1.44-beta login, profiles and startup component references

This optional Linux reference tool renders the **unchanged packaged Compose
components**, from the public [NuvioDesktop 0.1.44-beta release](https://github.com/NuvioMedia/NuvioDesktop/releases/tag/0.1.44-beta).
The matching public [tagged source](https://github.com/NuvioMedia/NuvioDesktop/tree/e0625970a7e5770780c90afb5daf435492607394)
is commit `e0625970a7e5770780c90afb5daf435492607394`.
The capture uses `ImageComposeScene`, density and desktop UI scale 1, dark theme,
English/US, and a synthetic repository state. It invokes the release
`AuthScreen`, `ProfileSelectionScreen` nested in `LaunchScreen`, and the startup
`LaunchScreen` component; the visible UI is not a recreated screenshot.
**It is not a full OS/window startup, integration, playback, live login,
real cloud sync, GPU, native accessibility or installed-package test.**

No user or production service data, private checkout, image assets, credentials,
or screenshots are inputs. Synthetic profiles are `fixture` (#A459D1), `Second
guest` (#41C79F), and for the compact extra three, `Third` (#EA864A), `Fourth`
(#6D9DE8), and `Fifth` (#DE7298). The synthetic user state is local and disposable
and never used for network access. The code only sets in-memory fixture flows,
uses actual wheel and click events, and draws components from the original
packaged JARs. The launcher checks every pinned input digest and installs a
kernel filter that refuses socket creation and io_uring before extraction and
execution, with explicit IPv4/IPv6/Unix EPERM tests; no fallback if this fails.
Each suite has a new HOME and XDG directories. No download is performed by the
tool.

## Inputs and run

Linux x86_64, Python 3.11+, libseccomp.so.2, dpkg-deb, native C compiler, installed
font stack and matching system libraries for the release's bundled Java/Skia.
The small C launcher invokes the JLI ABI in the packaged Java runtime; neither
the runtime nor release classes are changed.

Obtain the official
[Nuvio-Linux-x86_64-0.1.44-beta.deb](https://github.com/NuvioMedia/NuvioDesktop/releases/download/0.1.44-beta/Nuvio-Linux-x86_64-0.1.44-beta.deb)
(SHA-256 `f9ae4c005643722cb7a7e78a8bfcb00f1b30f46d0f74b8c6ac05df389d2e524c`).
For compiler dependencies use Maven Central artifacts with these exact
coordinates and save using the filename in the first column (without version
suffix). The Python tool verifies the complete SHA-256 for each.

| Filename | Maven coordinates |
|---|---|
| kotlin-compiler-embeddable.jar | org.jetbrains.kotlin:kotlin-compiler-embeddable:2.4.20 |
| kotlin-compose-compiler-plugin-embeddable.jar | org.jetbrains.kotlin:kotlin-compose-compiler-plugin-embeddable:2.4.20 |
| kotlin-daemon-embeddable.jar | org.jetbrains.kotlin:kotlin-daemon-embeddable:2.4.20 |
| kotlin-reflect.jar | org.jetbrains.kotlin:kotlin-reflect:2.4.20 |
| kotlin-script-runtime.jar | org.jetbrains.kotlin:kotlin-script-runtime:2.4.20 |
| kotlinx-coroutines-test-jvm.jar | org.jetbrains.kotlinx:kotlinx-coroutines-test-jvm:1.11.0 |

From this tool directory:

```sh
mkdir reference-output
python3 capture-account-reference.py \
    --tag 0.1.44-beta --deb /path/to/official-release.deb \
    --compiler-cache /path/to/compiler-jars --output reference-output
(cd reference-output && sha256sum -c ../reference-frame-sha256.txt)
```

The matrix covers 1280×720 (16:9), 1280×800 (16:10), 1024×768
(4:3), 1680×720 (21:9), 2560×720 (32:9), 700×576 (compact), and 1024×576.
There are two timestamps (frames 63,79; clock increment 16ms).
The compact suite captures 360×640 auth and five profiles at 700×576. Edit
suite starts with the same five profiles and uses wheel, Manage Profiles click
and another wheel to show Add Profile in slot six and Done. It saves frames
79,115,155,200,249; animation need not have settled at every timestamp.
Use `--suite matrix --sizes 1280x720` for one custom matrix viewport, or
`--suite compact` / `--suite edit` to run a single supplemental suite.

The reference hashes record actual public release render outputs from the
Linux test host. They are strict reproducibility receipts for that environment,
not a universal raster standard: font installations, JVM/Skia/system graphics
differences can change raster pixels. A mismatch requires investigation, not
fabricating a reference or silently modifying its expected values. The fresh portable-tool full replay reproduced all 53 frame hashes byte for
byte, with all matrix, compact and edit suites exiting successfully. See [measurements](reference-geometry.md) for precise anchors and source
layout rules. No output image is checked in.


## Optional installed Addons manager reference

Use the same pinned release, compiler dependencies, isolation and launcher with
`--surface addons`; the default account mode is unchanged. The public
`AddonsReference.kt` fixture uses two synthetic, metadata-only addon manifests
and a disposable anonymous profile; no install, refresh, Configure, delete,
plugin execution or real account access occurs. See
[Addons reference geometry and provenance](addons-reference-geometry.md).

```sh
mkdir addons-output
python3 capture-account-reference.py --surface addons \
    --tag 0.1.44-beta --deb /path/to/official-release.deb \
    --compiler-cache /path/to/compiler-jars --output addons-output
(cd addons-output && sha256sum -c ../addons-reference-frame-sha256.txt)
```

This suite takes genuine Addons frames in all seven matrix viewports, using
the released inline Settings route in wide windows and the released standalone
AddonsSettingsScreen in narrow windows. It uses actual wheel input for scrolling.
A fresh extended-tool replay reproduced all 49 Addons frame hashes byte for
byte. A second fresh run without --surface reproduced all 53 existing account
frame hashes byte for byte, verifying that the default behavior is unchanged.
No packaged assets or images are included.
