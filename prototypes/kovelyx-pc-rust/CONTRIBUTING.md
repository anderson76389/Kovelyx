# Contributing to Nuvio-rs

## Report a problem or suggest a feature

Search existing issues first. Choose **Bug report** for a reproducible problem or **Feature request** to describe a workflow you would like to improve. Include the build or commit, operating system and steps that another person can repeat.

Use a disposable profile and a sample video. Remove names, local paths, private media titles, account identifiers, add-on URLs and tokens from anything you share. For a possible vulnerability or credential leak, follow the [security policy](SECURITY.md) before posting details.

## Set up a checkout

Install [rustup](https://rustup.rs/) and the [desktop prerequisites](apps/desktop-gpui/README.md#run). Work on a branch based on `main`. There are two Cargo workspaces, each with a separate lockfile and toolchain. Run commands from the directory in the table so rustup selects the correct compiler.

| Directory | Contents | Toolchain |
| --- | --- | --- |
| Repository root | Shared Rust services in [crates/](crates/) | [Root pin](rust-toolchain.toml) |
| [apps/desktop-gpui/](apps/desktop-gpui/) | Native interface, shared app state and desktop integrations | [Desktop pin](apps/desktop-gpui/rust-toolchain.toml) |

Start with `cargo run --locked` in the desktop workspace. A local profile and local file playback work without credentials. For optional integrations, see [.env.example](.env.example). Export only the client settings you need in the build environment. Anyone receiving a binary can read values compiled into it. Keep private keys, live credentials, local databases and signing files out of commits and builds.

## Check your change

Run the checks that cover your change and include the results in your pull request. Some tests start local services and need loopback networking.

For shared services, run this from the repository root.

```sh
cargo test --workspace --locked
```

For the app, start at the repository root and enter the desktop workspace.

```sh
cd apps/desktop-gpui
cargo test --locked --bin nuvio-gpui
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

For packaging changes, run `python3 -B -m unittest discover -s apps/desktop-gpui/tools/package-native` from the repository root with Python 3.11 or newer. For logging changes, run `node --test tools/log-privacy.test.mjs` there with a current Node.js LTS release.

Use the [desktop checklist](docs/testing.md) for interactive changes and [Linux verification guide](docs/linux.md#verify-a-build) for generated clips and offscreen tests. For fixes, include a regression test when practical.

## Open a pull request

- Describe the user-visible change, how to reproduce it and any tradeoffs.
- List the tests you ran and identify the operating systems and hardware you actually used. Mark simulated services and skipped checks clearly.
- For a UI change, include a screenshot or short recording with sample data. For new assets or dependencies, include the source, license and any [required notices](docs/third-party.md).
- Review the diff for unrelated formatting, generated output, personal data and private configuration before pushing.

## Automatic checks

[Run Tests](.github/workflows/run-tests.yml) runs on pushes to `main` and pull requests targeting `main`. Separate Ubuntu jobs test the desktop and shared services, including playback and downloads with generated media. Three native builds check Debian packaging, Windows executable branding and the macOS app bundle. A new commit cancels older checks for the same pull request.

The [automatic checks](docs/testing.md#automatic-github-checks) also run offscreen journeys and simulated login. All automatic jobs use GitHub-hosted runners and a read-only repository token. Checkout discards credentials. The login job uses a disposable loopback client. Automatic builds receive no repository secrets and upload no binaries. Visual regression comparisons, real sign-in builds and distribution packages run only on manual request.

## Manual GitHub Actions

Open **Actions**, choose a workflow and select **Run workflow**. Downloads stay on the run for seven days. Publishing a release is a separate step.

| Workflow | Choices | Default |
| --- | --- | --- |
| [Build Windows](.github/workflows/windows-installer.yml) | x64 installer, standalone EXE or both | Installer on `main` |
| [Build Linux](.github/workflows/linux-native.yml) | amd64 Debian package, RPM, AppImage, Flatpak, all four, or an executable archive | All four packages on `main` |
| [Build macOS](.github/workflows/build-macos.yml) | App ZIP, DMG or both, for Apple Silicon, Intel or both | App ZIP for both on `main` |
| [Run Tests](.github/workflows/run-tests.yml) | [Select a Linux test suite](docs/testing.md#manual-test-suites) or run all five | Unit tests |

All three builds default to `profile=dist` with sign-in enabled on `main`.
Choose `release` for a faster optimized build. Turn off `account` to use only
a local profile. Linux and macOS also support local builds on other branches.

The build workflows check the selected files. The extra `verify` option runs
window and playback checks on the fresh build. It defaults on for Linux and
macOS and off for Windows. Check the run result even if a download is available.
