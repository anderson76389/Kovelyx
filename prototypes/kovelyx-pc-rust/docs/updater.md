# Checking for beta updates

In a build from this repository's platform workflows, go to **Settings → About → Check for updates**. Nuvio-rs checks the ten most recent [GitHub releases](https://github.com/haaihond/NuvioDesktop-rs/releases) when you click. **Open Nuvio-rs releases** opens that page in your browser.

A candidate must be a published GitHub prerelease with a numbered beta tag such as `v0.1.0-beta.1`. It must have a nonempty uploaded `gpui-release.json` inventory and the matching installer for your platform and architecture. On Linux that is the format you installed: a file named `package` beside the program says `deb`, `rpm`, `appimage` or `flatpak`. A copy without that file accepts any of them. The app compares version components numerically, so beta 10 follows beta 9. Development builds with a plain version such as `0.1.0` count as beta 0 of that version.

The checker ignores drafts, stable releases, other prerelease channels and incomplete uploads. It only reads release metadata. Verify the publisher and platform signature before downloading and installing an update yourself.

The AppImage also names the `.zsync` file of the newest beta, so tools such as AppImageUpdate can fetch only what changed. Nuvio-rs does not start them.

For a local build, set `NUVIO_GPUI_RELEASE_PAGE` to `https://github.com/haaihond/NuvioDesktop-rs/releases` in the build environment to enable these actions. An unset or different URL leaves both actions hidden.

- [Release discovery implementation and tests](../apps/desktop-gpui/src/desktop/release_check.rs)
- [Staging files for a release](../apps/desktop-gpui/tools/package-native/RELEASE.md)
