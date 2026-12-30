# Nuvio-rs desktop development

**Dedicated repository build:** Native code selects the installed JetBrains Sans family if available, then an already installed Inter family, otherwise the platform UI font. Neither font is downloaded or bundled. Inter is [SIL OFL 1.1](https://github.com/rsms/inter/blob/master/LICENSE.txt) and is an optional approximation rather than reference typography. Historical original-vs-GPUI measurements in this guide are not reproduced automatically on a system-font host.

The native app embeds the seven [Nuvio Desktop 0.1.44-beta wordmarks](https://github.com/NuvioMedia/NuvioDesktop/tree/e0625970a7e5770780c90afb5daf435492607394/composeApp/src/commonMain/composeResources/drawable) from the [native assets](assets/wordmark). Gold, Jade, Rose Gold, Arctic Blue and Graphite use their matching artwork. Other themes use the app icon selected in `app_icon.json` at launch, defaulting to Original. The lettering is part of each PNG.

Run with no arguments to start the native application. This migration is still in progress. GPUI reuses the existing Rust services, profile-scoped SQLite data and compile-time server configuration. Changes to the library, addons, recent searches and watch progress persist. Use an isolated OS account or the disposable fixture when testing.

## Run

From the repository root, enter this directory so rustup picks up the desktop app's Rust 1.100.1 toolchain. GPUI 0.3.0 uses `trim_prefix`, which is unstable on the main workspace's Rust 1.99.1.

```sh
cd apps/desktop-gpui
cargo run --locked                       # native app
cargo run --locked -- "/path/to/video.mkv" # standalone player
```

Without an argument the normal app opens; **Settings → Player → Open local video** also opens a file. An HTTP(S) URL also works as the argument. Avoid sensitive URLs in command lines, where shell history and process listings can retain them.

- **Linux** uses GPUI's Wayland and X11 backends. On Ubuntu 24.04 install the following packages. The file picker needs a working desktop portal.
  ```sh
  sudo apt install build-essential cmake pkg-config libasound2-dev libfontconfig1-dev libglib2.0-dev libdbus-1-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-dev libxcb1-dev libssl-dev libudev-dev libmpv2
  ```
  Use a system with functioning Vulkan or OpenGL drivers. Install `fonts-noto-color-emoji` for
  colour emoji in stream labels if your desktop does not already provide Noto Color Emoji.
- **Windows** needs MSVC build tools and the Windows SDK with `fxc.exe`. Put the trusted `libmpv-2.dll` and its runtime dependencies beside the executable in `target/debug/`.
- **macOS** needs the Xcode command line tools. Install mpv with Homebrew or stage `libmpv.2.dylib` with its dependencies beside the executable. GPUI compiles Metal shaders at runtime.

The debug build also accepts `NUVIO_LIBMPV_PATH` pointing to an absolute, trusted libmpv library. The app loads libmpv directly. You provide the runtime. Building and running the player requires no Node.js installation.

On macOS libmpv draws into an OpenGL layer under the window's contents, and HDR goes to screens that have the range for it. `NUVIO_GPUI_VIDEO=software` copies the frames through GPUI instead. `NUVIO_GPUI_HDR=off` tones HDR down on every screen, and `force` sends it to any.

A gamepad works on Linux and Windows unless it is turned off in the settings, and only
while the main window is in front. The arrows and Tab lead through the pages too. No real
gamepad was used in the tests.

## Controls

| Input | Action |
| --- | --- |
| O | Choose a video |
| Space | Play, pause or restart at the end |
| Left / Right | Seek backward or forward 10 seconds |
| Mouse Back / Forward during playback | Seek backward or forward 10 seconds per press |
| Mouse Back while browsing | Dismiss the active dialog or menu, then go back one screen per press. Forward has no browsing action. |
| Up / Down | Adjust volume by 10 percentage points |
| M | Mute or restore volume |
| A / S | Choose an audio or subtitle track |
| I | Show stream information |
| B | Cycle to the next audio track |
| V | Hide/show subtitles without changing the selected track; restore a track if off |
| G / H | Shift subtitle delay by −100 / +100 ms |
| Backquote | Open/close playback speed |
| Up / Down in Audio or Speed | Move to the previous/next choice, wrapping at either end |
| F / F11 | Toggle fullscreen (also Control+Command+F on macOS) |
| P | Move video to a floating window or return it to the main window |
| Escape | Dismiss the current panel or mode, close playback, then exit |

Drag the timeline to seek. The bottom controls switch between Fit and Fill and open the speed, audio and subtitle menus. Click the clock to switch between elapsed and remaining time. The volume slider runs from 0% to 200% with normal volume at the midpoint. The lock in picture-in-picture hides the controls until you click the unlock badge or press Escape.

## Video path and limitations

GPUI renders the player and its controls. The shared `nuvio-player` crate handles dynamically loaded libmpv, session state, track labels and playback snapshots.

A client thread handles mpv commands and events. A separate render thread owns the software render context. A capacity-one notification and a latest-value channel keep frames bounded. GPUI composites the image and controls, releasing old atlas entries. Picture-in-picture shares the session. Window placement and stacking depend on the window manager.

**This path is for verifying integration and controls.** The portable fallback asks mpv for a copy-capable hardware decoder and allows software fallback. It renders to the active window’s physical pixel size (including HiDPI and picture-in-picture), retaining the source display aspect and never upscaling decoded pixels. A sufficiently large surface can receive 3840×2160 or DCI 4K; frames are bounded to 4096 pixels per edge and 4096×2160 pixels in area, including for pathological source dimensions. Until layout is available, the fallback limits the longest edge to 1280 pixels. Frames are still uploaded as opaque 8-bit BGRA: this path is neither zero-copy nor HDR, Dolby Vision or RTX processing. Native resolution is not a measurement of sustained 4K playback performance.

- `NUVIO_GPUI_DIAGNOSTICS=1` prints first frame timing, source and output dimensions, mpv's reported hardware decoder, playback state changes and renderer shutdown. At shutdown it reports prepared frame/byte counts, total and worst CPU frame-preparation time, and counts in ≤4, ≤8, ≤16.667, ≤33.333 and >33.333 ms buckets. These include the portable draw and alpha preparation, not GPU uploads or on-screen frame timing. It omits filenames and URLs.
- `NUVIO_GPUI_HWDEC=no` forces software decoding for diagnostics. Without this override the player requests `auto-copy`. Check `hwdec-current` during playback to verify which decoder actually ran. Both modes use the same portable presentation path.

## Verify

```sh
cargo fmt -- --check
cargo build --locked
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
bash tools/test-playback.sh
```

The last command needs FFmpeg and libmpv. It generates a local test pattern with two audio tracks and a subtitle. It checks decoded pixels, paused surface resizing, track selection, seek, resume, playback speed, volume, repeated teardown and a real 3840×2160 render without a display server. Audio is decoded to a null output for this test. For this migration, run the checks locally. Use the same frozen revision for native rendering, media decoding and each release comparison. The optional X11 window harness requires a real local display-server socket. A successful build alone does not verify Windows/macOS startup, playback, HDR or compositor behavior.

### Compare with [0.1.44-beta](https://github.com/NuvioMedia/NuvioDesktop/releases/tag/0.1.44-beta)

On Linux, use the debug build from the previous step. The first script needs FFmpeg, Xvfb, xauth, x11-utils, Openbox, D-Bus, xdotool, a Vulkan driver and Python with Pillow. The second needs Git, Python with Pillow and Playwright, and Chromium.

```sh
bash tools/test-window.sh
python3 tools/compare-hud.py --reference /path/to/player-ui
```

The window test plays a neutral clip on a private X display, seeks to five seconds and captures the actual GPUI client area. It checks that playback survives moving to picture-in-picture, returning, resizing and seeking again. For this optional comparison, supply a local copy of the 0.1.44-beta overlay containing `controls.html`, `controls.css`, `controls.js` and their companion files. The script checks the controls against the release Git blobs and renders them locally with the same English title and playback state. Playwright intercepts all requests. Pass `--fonts /path/to/fonts` to supply JetBrains Sans TTFs.

Open `target/hud/compare.html` to move the divider between the two screenshots and inspect the measured centers. The report is self-contained. The same directory contains each pair of PNGs and its `points-*.json` coordinates. The test compares the centers of the bright foreground pixels inside the release control bounds. The tolerance per axis is three pixels, or five at 640px where the labels truncate. This measures the paused controls at 1× scale. It does not check every pixel, animation, hover state or panel.

For an interactive check, play a local clip, pause, scrub, switch tracks, resize and enter fullscreen. Open and close picture-in-picture during playback and check that the playhead continues. Repeat on Windows, macOS, X11 and native Wayland. Verify color, hardware decoding and audio sync on physical devices before replacing a production player host.


### In-process GPUI visual regression (Linux)

No X server or compositor is needed for this additional fixture. It uses GPUI’s real text shaping, image atlas and offscreen renderer. A hardware Vulkan adapter or Mesa software Vulkan is required. The opt-in Cargo feature is confined to this workspace. The test drives the focused player window with GPUI key input, checks the resulting commands, and captures the real Player at a fixed paused state. The independent libmpv tests above verify the decoder and command effects; the two tests are not a physical end-to-end playback claim.

```sh
export NUVIO_HUD_CAPTURE_DIR="$PWD/target/headless-hud"
cargo test --locked --features offscreen-fixtures hud_capture::capture_release_hud_states -- --ignored --test-threads=1
NUVIO_HUD_STRICT=1 python3 tools/compare-hud.py --reference /path/to/player-ui
python3 -m unittest discover -s tools -p 'test_visual_pair.py'
```

The comparer verifies the release source blobs, intercepts every page request and runs Chromium with its sandbox enabled. Set `NUVIO_HUD_CHROMIUM` to an installed Chromium executable or `NUVIO_HUD_BROWSER=bundled` to use Playwright’s matching install. The default output for the original X11 flow remains `target/hud`. Strict mode adds a two-pixel budget on all painted anchor edges, beyond the existing control-center checks. Color differences are measured across the whole viewport and reported separately. [Checked screenshots and numerical results](../../docs/gpui/player-hud/README.md).

For another screen, supply real reference/native PNGs with identical fixture state, viewport and device scale. The generated `points-manifest-<width>.json` shows the format: it names the screen, state, pixel dimensions, relative image paths, each anchor’s search box and target color, and the error budgets. Run `python3 tools/visual_pair.py manifest.json --out result` to produce the numerical report and an amplified difference image. A missing anchor, mismatched viewport or exceeded declared budget fails the run; no source is resized to manufacture a match.

### Repeatable portable player measurements

```sh
python3 tools/profile-playback.py --profile release --size 3840x2160 --cycles 3 --software
```

FFmpeg generates a local moving six-second, 24-fps MPEG-4 fixture. The script runs only the test executable during measurement; build and clip generation are excluded. It reports first full-sized frame and teardown latency per session, distinct latest frames independently observed, prepared frame count/bytes and wall-time buckets, plus test-process CPU time and high-water RSS where available. Linux also samples current RSS after each session closes and its final image is dropped. A greater RSS can reflect retained allocator/decode caches, not necessarily a leak. Remove `--software` to request automatic copy-capable decode. These are offscreen observations: they cannot establish presented FPS, GPU utilization, HDR or audio sync.

### Playback errors

A failed stream or file now opens the release-style playback-error overlay with a generic, credential-free message. **Go back** or Escape clears the failed standalone session and returns to the chooser. A file-picker availability notice is distinct from a playback failure. The media suite also checks recovery from a missing file into a fresh valid clip. The offscreen fixture captures the error before the first frame at 1024×576 and 640×360 and checks the compact hover fill separately, and dispatches both Escape and a real GPUI mouse click. When those images exist, the visual comparer checks them as well. See the [error captures](../../docs/gpui/player-error/README.md) and [optimized portable performance measurements](../../docs/gpui/performance/README.md).


## Native application verification

On Linux with Vulkan (a software adapter is sufficient), real fonts, FFmpeg and libmpv, run `bash tools/verify-desktop.sh`. This creates disposable config and cache directories, a generated test clip and an isolated loopback addon. It exercises no-argument startup logic, real HTTP → catalog → details → stream selection → decoding, library persistence, Escape, watch-progress persistence and navigation back to Home. Screenshots are saved to the directory printed on completion. It does not access a personal account or a remote media service. Use the existing `tools/visual_pair.py` with equivalent upstream captures rather than treating test pixels as release pixels.

The same smoke also uses a local anonymous account to create/switch real profiles, exercise native editing, sign out, and assert a previously issued handle is revoked. For a release-source geometry check of the four selected sidebar pills, run `python3 tools/verify-shell-geometry.py <printed-fixture-directory>` (Pillow required). It is deliberately separate from a paired capture of the release.


### Native application links, local verification and packaging

Run `nuvio-gpui` without arguments for the app. A local video argument still opens the standalone player. Use `nuvio-gpui --open-uri 'nuvio-gpui://...'` for a supported app link (quote it in your shell); invalid app links produce a nonzero exit rather than being treated as media. For package paths and protocol registration see [native packaging](../../docs/gpui/native-packaging/README.md). Start with `tools/verify-desktop.sh` for the native app, `tools/test-playback.sh` for actual decoding and `tools/profile-app.sh` for observational navigation timings. Each uses disposable application data; see [current test results](../../docs/gpui/CURRENT.md) for platform coverage and remaining checks.

