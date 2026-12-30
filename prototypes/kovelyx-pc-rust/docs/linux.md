# Linux desktop

The native GPUI app supports X11 and Wayland. Install Rust through rustup and
the system packages in the [desktop prerequisites](../apps/desktop-gpui/README.md#run).
Check that your display session has a working graphics driver and desktop portal.
Playback uses the system libmpv runtime. Testing the root workspace also
requires GTK 3 development files for `nuvio-platform`. On Debian or Ubuntu,
install `libgtk-3-dev` before running `cargo test --workspace --locked` from the root.

## Build and run

Start at the repository root. Enter the app directory before running Cargo so
rustup uses the desktop toolchain and Cargo reads the desktop lockfile.

```sh
cd apps/desktop-gpui
cargo build --locked
cargo run --locked
```

To start the standalone player, run `cargo run --locked -- /path/to/video.mkv`
from the same directory. Use a disposable user account when testing persistent
settings or profiles.

## Picture-in-picture

Press `P` during playback to open the video in a separate window. You can
minimize the main window and press `P` in the video window to return.

On X11 and XWayland, Nuvio asks the window manager to keep the video above
normal windows. On native Wayland, the compositor controls stacking. Use
your desktop's **Always on Top** action or a window rule matching the app ID
`io.github.haaihond.NuvioRs.PiP`. For example, on Sway you can add this rule
to float the video and keep it visible across workspaces.

```text
for_window [app_id="^io[.]github[.]haaihond[.]NuvioRs[.]PiP$"] floating enable, sticky enable
```

## Verify a build

- Run `cargo test --locked --bin nuvio-gpui` for the desktop unit tests. The
  simulated services need loopback sockets.
- With FFmpeg and libmpv installed, run `bash tools/test-playback.sh` for
  generated clips, subtitle selection and decoder tests.
- Run `bash tools/verify-desktop.sh` for offscreen app journeys. These need a
  Vulkan adapter or software Vulkan and use temporary application data.
- For a real display check, run the [native checklist](testing.md) and record
  whether the session uses X11 or Wayland.

For the packages, follow [Linux packaging](gpui/native-packaging/README.md#linux-packages).
[Build Linux](../.github/workflows/linux-native.yml) defaults to `dist` with
sign-in enabled on `main`. Choose `release` for a faster build or turn off
`account` for a local profile. Other branches support local builds only.
Choose one of `deb`, `rpm`, `appimage`, `flatpak` and `executable`, or `all` for the
four packages. All of them have the same executable and engines. For a Debian build,
the workflow checks the package metadata, compares the extracted executable with the
build and uses that copy for window tests. It installs the RPM on Fedora and openSUSE,
starts the AppImage on Fedora, Arch and Debian, and installs the Flatpak. With `verify` enabled, it checks playback, X11
startup, fullscreen, picture-in-picture and Wayland startup. The offline Wayland
check looks for the sign-in form or local Home screen according to `account`.
Local builds also exercise Settings and profile editing on X11.
