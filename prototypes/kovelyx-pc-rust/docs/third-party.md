# Third-party credits and distribution checks

The [project license](../LICENSE) is GPL-3.0-only. Individual components retain their own terms. This guide identifies sources and existing notices for maintainers preparing a distribution.

## Desktop interface and assets

| Component | Origin and notices |
| --- | --- |
| Desktop design and resources | [Nuvio Desktop](https://github.com/NuvioMedia/NuvioDesktop) is the upstream reference. The [import notes](archive/MIGRATION_BASELINE.md) and [asset inventory](archive/IMPORT_ASSETS.tsv) document the original selection and changes. |
| Wordmarks, icons and ratings | The [wordmarks](../apps/desktop-gpui/assets/wordmark/) come from [the 0.1.44-beta artwork](https://github.com/NuvioMedia/NuvioDesktop/tree/e0625970a7e5770780c90afb5daf435492607394/composeApp/src/commonMain/composeResources/drawable). The [rating marks](../apps/desktop-gpui/assets/ratings/) come from upstream revision `7ecfd69ec`. Brand and service marks belong to their respective owners. |
| Translations | [Interface dictionaries](../assets/i18n/) are derived from Nuvio Desktop Compose resources. The [import script](../tools/import-i18n.mjs) records the source revision and mappings. |
| Material icons | [Vector paths](../apps/desktop-gpui/assets/material-paths.tsv) were extracted from Compose Material Icons 1.7.3 by [the icon tool](../tools/material-icons.py). See [Google Material Design Icons](https://github.com/google/material-design-icons) and the [Apache 2.0 license](../apps/desktop-gpui/vendor/gpui_renderer_wgpu/LICENSE-APACHE). |
| Fonts | The desktop app uses installed fonts. It looks for JetBrains Sans, then Inter, then the platform UI font. Neither named font is bundled. |
| GPUI | [GPUI](https://www.gpui.rs/) 0.3.0 is Apache-2.0. The vendored renderers document local changes for [wgpu](../apps/desktop-gpui/vendor/gpui_renderer_wgpu/README.md) and [Direct3D 11](../apps/desktop-gpui/vendor/gpui_renderer_d3d11/README.md). Preserve their respective [wgpu](../apps/desktop-gpui/vendor/gpui_renderer_wgpu/LICENSE-APACHE) and [Direct3D](../apps/desktop-gpui/vendor/gpui_renderer_d3d11/LICENSE-APACHE) license files. |

## Playback, engines and speech

- **libmpv and FFmpeg** use licenses that depend on the exact build and enabled components. The [Windows runtime notice](../apps/desktop-gpui/tools/package-native/windows-runtime-notices.txt) lists the versions, dependencies and upstream sources for the pinned Windows payload. A system installation can differ. The AppImage includes libmpv and its libraries from the packages of Ubuntu that built it. `usr/share/doc/nuvio-rs/libraries` in it lists their versions and has their licenses. The [Flatpak recipe](../apps/desktop-gpui/tools/package-native/flatpak/io.github.haaihond.NuvioRs.yml) names the source and hash of each library it builds.
- **Torrent and Usenet engines** have separate distribution terms. See the [torrent](../tools/nuvio-engine-pin.json) and [Usenet](../tools/usenet-engine-pin.json) pins, the Windows runtime notice and the [Usenet engine notice](../licenses/usenet-engine/Usenet-engine-NOTICE.md) with its [component licenses](../licenses/usenet-engine/).
- **Subtitle synchronization** derives from NuvioTV-Reshaped. The [audio sync notice](../licenses/audio_sync_NOTICE.md) credits the bundled converted Silero VAD weights (MIT), optional [sherpa-onnx runtime](../apps/desktop-gpui/tools/package-native/windows-runtime.json) (Apache-2.0) and separately downloaded speech model. [Linux](../apps/desktop-gpui/tools/package-native/linux-runtime.json) and [macOS](../apps/desktop-gpui/tools/package-native/macos-runtime.json) packages include the same version. Check the MIT notice for ONNX Runtime when bundling it.

The [macOS runtime notice](../apps/desktop-gpui/tools/package-native/macos-runtime-notices.txt) lists the license and source of each library in the macOS app. They are the files that Nuvio Desktop ships, each pinned by its hash.

## Rust dependency review

The initial review covered 976 distinct registry package versions across the [root](../Cargo.lock) and [desktop](../apps/desktop-gpui/Cargo.lock) lockfiles. All declared a license in Cargo metadata. This count includes optional, development, build and platform-specific dependencies. An installed package can contain a smaller set.

To repeat the inventory, run `cargo metadata --locked --all-features --format-version 1` from each workspace. Compare package name, version and source across both results. Keep raw metadata local because it contains absolute paths.

Review compound license expressions and any applicable notices. For example, `self_cell` offers an Apache-2.0 option. MPL-2.0 components include the Symphonia crates, `selectors` and `cssparser`. Check source availability obligations for covered files and preserve any changes to them.

## Before publishing

- Confirm permission to redistribute upstream artwork, service marks and branding. Attribution alone does not grant trademark rights.
- Inspect each final [installer or archive](installer-review.md). Record the code revision, enabled features and actual libraries, engines and assets shipped. Check licenses against the exact runtime builds, including transitive dependencies.
- Include applicable copyright notices, licenses and modification notices with the artifacts. Verify the source link resolves publicly to the matching revision and make corresponding source and build instructions available as required.
- Check every platform separately. Windows stages the [licenses directory](../licenses/) alongside runtime notices. The [packager](../apps/desktop-gpui/tools/package-native/package.py) puts them under `usr/share/doc/nuvio-rs` on Linux and in `Contents/Resources` on macOS. Verify the installed files on each target before release.
