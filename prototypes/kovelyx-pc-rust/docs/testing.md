# Native desktop test checklist

Record the commit, OS, architecture, display scale and whether the build uses a
local profile or supports sign-in. Use disposable data and simulated services.
Keep credentials, personal media paths and signed URLs out of reports.

## Local checks

From the repository root, enter `apps/desktop-gpui` and run the relevant checks.

```sh
cargo test --locked --bin nuvio-gpui
cargo test --locked --bin nuvio-gpui services::sync
```

The second command selects the account sync tests for a focused rerun.
See [Linux verification](linux.md#verify-a-build) for generated media and
offscreen tests. For other platforms, use the [native build guide](../apps/desktop-gpui/README.md).

## Automatic GitHub checks

Pushes to `main` and pull requests targeting `main` run the unit suite. The desktop and root workspaces use separate Ubuntu runners. The desktop job also tests the login, journey, window and visual comparison helpers. It generates local media for libmpv playback, movie and episode downloads, and streaming and offline playback through a simulated media server. These tests run separately from the default Rust tests because they need FFmpeg, libmpv and disposable fixtures.

In parallel, the native build jobs compile a local-profile build on each platform.

| Host | Check |
| --- | --- |
| Ubuntu 24.04 | Verify the Debian package, launcher and CLI, then test playback and picture-in-picture on a virtual X11 display |
| Windows Server 2022 | Compile against the installed SDK and verify the product name and file description |
| macOS 15 | Assemble an app bundle, validate its property list and compare the executable to the build output |

Pull requests targeting `main` and pushes to `main` also run `journeys` and `login`. These jobs exercise offscreen app interactions and the native login form against isolated local services. Both jobs count toward the successful push run required for beta publishing.

Run `quality` manually for formatting and Clippy. Use the [manual build workflows](../CONTRIBUTING.md#manual-github-actions) to verify distribution packages and sign-in builds.

## Manual test suites

[Run Tests](../.github/workflows/run-tests.yml) runs the selected jobs on separate
Ubuntu runners. Choose the smallest suite that covers the change.

| Suite | Coverage |
| --- | --- |
| `unit` | Desktop and shared Rust tests, generated-media playback and downloads, test helpers, packaging tools, client configuration, package policy and architecture checks |
| `quality` | Desktop formatting and Clippy with warnings treated as errors |
| `journeys` | Offscreen GPUI interactions against isolated synthetic services |
| `login` | A disposable client and a simulated password grant with only loopback networking. The binary stays on the runner. |
| `visual` | Search comparison against the pinned reference and native startup checks. Only numeric results are uploaded. |
| `all` | All five manual suites |

Visual regression comparisons run only when you manually select `visual` or `all`.
Use `main` for manual runs of `login` and `all`. To check a packaged app or native playback,
select `verify` in the matching [platform build](../CONTRIBUTING.md#manual-github-actions).

## Historical visual comparisons

The [reference tools](../apps/desktop-gpui/tools/reference-app/) compare specific builds to the original Linux release. With Python and Pillow installed, the following verifier tests run from the repository root without any saved screenshots.

```sh
python3 -B apps/desktop-gpui/tools/reference-app/test_screen_matrix.py
python3 -B apps/desktop-gpui/tools/reference-app/test_m11_screen_matrix.py
```

Full test discovery in that directory also runs four modules that require the original, checksum-pinned PNGs. The [source import](archive/MIGRATION_BASELINE.md) omitted those images. Follow the capture notes for each comparison and keep the regenerated frames local.

| Comparison | Where the verifier looks for the frames |
| --- | --- |
| [Add-on removal](gpui/native-addon-delete-reference/README.md) | `docs/gpui/native-addon-delete-reference/release/` |
| [Continue Watching](gpui/native-continue-watching-actions/README.md) | `docs/gpui/native-continue-watching-actions/` or `CW_CALIBRATION_REFS` |
| [Watched episodes](gpui/native-episode-watched-reference/README.md) | `docs/gpui/native-episode-watched-reference/release/` or `EPISODE_WATCHED_RELEASE` |
| [Hero sources](gpui/native-hero-source-picker/README.md) | `docs/gpui/native-hero-source-picker/release/` or `HOME_HERO_REFERENCE` |

A passing verifier test checks the comparison code. A visual result requires the matching release and native captures.

## Installed application

- [ ] Launch without arguments. Verify the expected profile or sign-in page,
      then close and reopen the app.
- [ ] Use keyboard and pointer navigation in narrow and wide windows. Check
      that sign-in, profile selection and Settings show the expected wordmark.
- [ ] With a simulated account, switch between inherited and independent add-on
      lists. Check names, order and enabled states. Check for unwanted writes
      using the [sync fixtures](gpui/native-account-sync/README.md#checks).
- [ ] Open a title from Home, select a stream, play it, seek, switch subtitles
      and audio tracks, enter and exit fullscreen, then return to Home.
- [ ] Play a local file, enter and leave picture-in-picture, then close the
      app and check that playback stops. Confirm resume behavior after restart.
- [ ] Verify the [package](installer-review.md) on a clean host. Record skipped
      steps and distinguish results from offscreen fixtures and installed builds.

The [archived checklist](archive/TESTERS_CHECKLIST.md) and
[release notes](archive/TESTERS_RELEASE_NOTES.md) describe the retired desktop client.
