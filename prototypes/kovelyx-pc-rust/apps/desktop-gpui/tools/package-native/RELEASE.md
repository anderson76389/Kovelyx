# Stage a Nuvio-rs beta locally

This is not a publisher or updater. Use installers produced by the native
package command, for the current GPUI Cargo version. Package/sign notarized
release artifacts in an authorized platform environment first; this command
accepts local files, not signing credentials or remote URLs.

```sh
python3 apps/desktop-gpui/tools/package-native/stage_release.py \
  --output /existing/local-dir/gpui-release \
  /built/nuvio-rs_0.1.0-beta.1_amd64.deb
```

You can add the RPM, the AppImage with its `.zsync` file, the Flatpak and the native
Windows and macOS packages to the same command, or stage only one platform. The output must not already exist. It contains unchanged installer
bytes, `SHA256SUMS`, and `gpui-release.json` (schema version, product/version,
platform, architecture, format, filename, length, SHA-256). This command checks filenames
and versions, not package contents, authenticity, publisher identity or platform
signatures. Checksums are for copy/inventory verification, not a trust root.
The JSON is local inventory, not an update feed. A run does not create tags, sign,
notarize, install, upload or invoke CI.

## Beta discovery

The three manual build workflows enable [beta checks](../../../../docs/updater.md)
against the public [NuvioDesktop-rs releases](https://github.com/haaihond/NuvioDesktop-rs/releases).
Local builds can opt in by setting
`NUVIO_GPUI_RELEASE_PAGE=https://github.com/haaihond/NuvioDesktop-rs/releases` at build time.

For a numbered beta, use the same version throughout the desktop manifest,
lockfile and installer names. For example, a build of `0.1.0-beta.1` uses tag
`v0.1.0-beta.1`. Mark the GitHub release as a prerelease. Include the staged
inventory and the corresponding installers. A plain development build is
suitable for local packaging tests but cannot be discovered as a beta.

The app reads GitHub metadata only after a click. It checks filenames and upload
state. It never follows asset links, downloads packages or installs updates.
Verify the final artifacts, licenses, corresponding source and platform signatures
before distribution.

### Offline Windows SDK shader export

See [the exact-source Windows shader export guide](windows-shaders/README.md) for transferring all 16 release shader objects from an already trusted Windows SDK installation. Verification does not link or launch the Windows app.

### Application icons

The package icons in `apps/desktop-gpui/assets/icons` come from
[Nuvio Desktop's desktop resources](https://github.com/NuvioMedia/NuvioDesktop/tree/56d73f7dffe1306def8b8444b5c04adfa4062dbc/composeApp/src/desktopMain/resources/icons).
Use `app-icon-original-transparent.ico` for Windows,
`nuvio-app-icon-transparent.icns` for macOS and the original transparent PNG
scaled to 512 × 512 for Linux. Rebuild the Windows executable after icon
changes. GPUI loads icon resource 1 from the executable, while NSIS reads
the ICO separately at packaging time.
