# Native installers

Use the [native packaging guide](gpui/native-packaging/README.md) for the commands,
required runtime files and platform checks. The packager takes an already built
executable and writes to a new output directory.

The platform workflows are manual. Automatic [pull request checks](testing.md#automatic-github-checks) build disposable local-profile binaries without uploading them. The public workflows never pass repository secrets into a build. Sign-in builds use the provider’s published client settings.

## Windows

Run [Build Windows](../.github/workflows/windows-installer.yml) on `main`.
Choose `installer`, `executable` or `both`. Both build profiles use optimizations.
Use `release` for a faster test build or `dist` for extra optimization across
crates when distributing the app. Turn off `account` to build a local profile only.

All builds check the compiled shaders, GUI subsystem and command-line output.
Installer builds also test installation, update and removal. With `both`, the
installer and standalone EXE use the same compiled program and service settings.
The [standalone EXE](gpui/windows-build-variants.md) needs a separate playback runtime.
The optional `verify` checks the window with outbound traffic blocked and tests
the decoder with MSYS2 mpv.

## Linux and macOS

Both workflows default to `dist` with sign-in enabled on `main`. Choose
`release` for a faster build. Turn off `account` to use a local profile only.
Selecting `all` or `both` packages the same executable in every format.

- [Build Linux](linux.md#verify-a-build) can produce [a Debian package, an RPM, an AppImage and a Flatpak](gpui/native-packaging/README.md#linux-packages).
  The first two declare system dependencies including libmpv. The other two include it.
- [Build macOS](../.github/workflows/build-macos.yml) creates an Apple Silicon or Intel
  [app ZIP or disk image](gpui/native-packaging/README.md#macos-app-and-disk-image)
  or one of each. Both include libmpv and the engines. Other branches support local builds only.
  The workflow skips distribution signing and notarization.

## Before distribution

Record the source commit, host, architecture, build options and package hash.
Verify the publisher and platform signature independently. Run the
[desktop checks](testing.md) on a clean host with the intended package.
Building a package leaves publication and [release discovery](updater.md) separate.
