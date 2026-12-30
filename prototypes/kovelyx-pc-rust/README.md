# Kovelyx PC, essai en Rust

Prototype de Kovelyx pour Windows, à comparer avec l'application actuelle. Il ne la remplace pas et n'est pas publié.

- Code repris de [NuvioDesktop-rs](https://github.com/haaihond/NuvioDesktop-rs) au commit `4c91783` (haaihond, kernexshadow et leurs contributeurs), lui-même issu de [Nuvio Desktop](https://github.com/NuvioMedia/NuvioDesktop).
- Licence GPL-3.0, voir [LICENSE](LICENSE) et [les crédits](docs/third-party.md).
- Le fichier Windows est construit par le workflow `.github/workflows/prototype-pc-rust.yml` de Kovelyx.

Le texte d'origine suit.

---

<p align="center">
  <img src="apps/desktop-gpui/assets/app_icons/app_icon_original_transparent.png" width="86" alt="Nuvio logo">
</p>

# Nuvio-rs

A native desktop client for [Nuvio](https://github.com/NuvioMedia/NuvioDesktop), built with Rust, [GPUI](https://www.gpui.rs/) and libmpv. Play a local file, browse catalogs from your add-ons or media server, and resume watching from your profile.

**Beta.** Find published builds on [GitHub Releases](https://github.com/haaihond/NuvioDesktop-rs/releases). Choose **Settings → About → Check for updates** to [check for newer betas](docs/updater.md). See the [current test results and known gaps](docs/gpui/CURRENT.md) before relying on a build.

| [Player](docs/screenshots/player.png) | [Appearance settings](docs/screenshots/appearance.png) |
| --- | --- |
| ![A local video paused with the seek bar, volume and playback controls visible](docs/screenshots/player.png) | ![Settings showing theme colors, AMOLED black and app language](docs/screenshots/appearance.png) |

*Captured on Linux with a local profile and a generated test video.*

## What you can do

- Open a file directly or search the catalogs you connect. A new local profile starts with no content sources.
- Keep a library, recent searches and watch progress for each profile.
- Switch audio tracks and subtitles, change playback speed or move the player into picture-in-picture.
- Choose a theme, language and layout. Navigate with a keyboard or mouse.

## Install a beta

Open [Releases](https://github.com/haaihond/NuvioDesktop-rs/releases) and choose an installer under **Assets**. The first beta is unsigned. Verify the source and compare the file hash with `SHA256SUMS` before installing. Use a disposable profile for testing. The RPM, the AppImage, the Flatpak and the Intel disk image come with the betas after 0.1.0-beta.1. The disk image of that beta needs mpv from Homebrew. Later ones include the playback runtime.

| Platform | Download | Installation |
| --- | --- | --- |
| Windows x64 | `Nuvio-rs-…-x64-Setup.exe` | Run the installer. It includes the playback runtime. |
| Debian or Ubuntu x64 | `nuvio-rs_…_amd64.deb` | Install the local file with APT to include system dependencies. |
| Fedora or openSUSE x64 | `nuvio-rs-….x86_64.rpm` | Install the local file with DNF or Zypper to include system dependencies. |
| Other Linux x64 | `Nuvio-rs-…-x86_64.AppImage` | Make it executable and run it. It includes the playback runtime and needs glibc 2.39 or newer. |
| Any Linux x64 with Flatpak | `Nuvio-rs-…-x86_64.flatpak` | Run `flatpak install --user` with the local file. It includes the playback runtime. |
| macOS on Apple Silicon or Intel | `Nuvio-rs-…-arm64.dmg` or `Nuvio-rs-…-x86_64.dmg` | Open the disk image and drag Nuvio-rs into Applications. It includes the playback runtime and needs macOS 12 or newer. The app is unnotarized. |

## Install from source

Install [Rust through rustup](https://rustup.rs/) and follow the [platform setup instructions](apps/desktop-gpui/README.md#run). The desktop workspace selects its own Rust version when you enter its directory.

| Platform | Build and playback requirements |
| --- | --- |
| [Linux](docs/linux.md) | X11 or Wayland, a working graphics driver, development libraries and system libmpv |
| Windows x64 | MSVC build tools, Windows SDK with `fxc.exe` and a trusted `libmpv-2.dll` with its dependencies beside the executable |
| macOS | Xcode command line tools and mpv from Homebrew or a compatible libmpv runtime |

From the repository root, start the app with a local profile. No account keys are required.

```sh
cd apps/desktop-gpui
cargo run --locked
```

To try the player directly, run this from the same directory with a video you own.

```sh
cargo run --locked -- "/path/to/video.mkv"
```

Press **Space** to pause, **S** to choose subtitles and **P** for picture-in-picture. See [all player controls](apps/desktop-gpui/README.md#controls). Settings and library changes persist, so use a disposable profile for testing.

## Development

[GitHub Actions](.github/workflows/run-tests.yml) tests the Rust workspaces and builds the app on Linux, Windows and macOS for pull requests and pushes to `main`. See [what each platform checks](docs/testing.md#automatic-github-checks).

- [Contribute or report a bug](CONTRIBUTING.md) · [Report a security issue privately](SECURITY.md)
- [Test the desktop app](docs/testing.md) · [Build and verify installers](docs/installer-review.md) · [How release checks work](docs/updater.md)
- [Migration history and archived comparisons](docs/archive/README.md)

## License and credits

This project builds on [Nuvio Desktop](https://github.com/NuvioMedia/NuvioDesktop). The project code is licensed under [GPL-3.0-only](LICENSE). See [third-party credits and notices](docs/third-party.md) for artwork, translations, runtime components and other dependencies.
