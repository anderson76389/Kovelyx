# Publish a Nuvio-rs beta

The [publisher](../.github/workflows/publish-beta.yml) attaches the actual EXE, DEB, RPM, AppImage, Flatpak and DMG files to an existing GitHub prerelease draft. GitHub Actions wraps the intermediate artifacts in ZIP files. Users download the installers directly from the release.

1. Choose a new numbered beta such as `0.1.0-beta.2` in the desktop Cargo manifest and lockfile. Push to `main` and record the full commit SHA and successful **Run Tests** run ID.
2. On that same revision, run **Build Windows** with `installer`, **Build Linux** with `all` and **Build macOS** with `dmg` for `both` architectures. Select `dist` and enable sign-in on each. Wait for successful completion and [review the packages](installer-review.md), [licenses and sources](third-party.md).
3. Prepare the notes and create a draft with `gh release create "v$version" --target "$sha" --draft --prerelease --latest=false --notes-file notes.md`. Describe the supported architectures, platform dependencies and signing status. Record its ID with `gh api repos/haaihond/NuvioDesktop-rs/releases --jq '.[] | select(.draft) | [.id, .tag_name]'`.
4. Update `.github/beta.json` with that version (without the leading v), source SHA, draft ID and the four numeric workflow run IDs. **To publish**, commit the file on main with the exact message `Publish beta v0.1.0-beta.2` using the intended tag. An ordinary commit lets you review the file first. You can also run **Publish beta** manually on main with the matching tag.
5. Check the public release, tag and [in-app beta check](updater.md). A read-only job checks the exact Debian package on Wayland again before upload. This can resolve a failure limited to the Wayland screen check in the build. Any other failed build step blocks publication. The publisher verifies the workflow origin, build profile, archive digests, installer checksums, file types and uploaded assets. It rejects changed binaries and never replaces an existing asset. If an upload stops, check the draft and rerun the job before the seven-day build artifacts expire.

Publication is separate from signing and notarization. Checksums only verify file integrity.
