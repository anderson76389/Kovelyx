//! GPUI-only native Windows libmpv choice; never enumerates PATH or the working
//! directory. The caller passes exactly the current executable and the one
//! existing supported developer path. Does not load or inspect DLL contents.
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

const PRIMARY: &str = "libmpv-2.dll";
const ALIAS: &str = "mpv-2.dll";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RuntimeOrigin {
    Adjacent,
    Developer,
    DebugOverride,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RuntimeError {
    NotFound,
    Unreadable,
    AmbiguousBundle,
    Incompatible,
    IncompatibleAbi,
    ExecutableLocation,
    InvalidOverride,
    AlreadyLoadedDifferent,
}

impl RuntimeError {
    /// UI strings are deliberately static. Never interpolate paths or native
    /// loader diagnostics (which can include user names, paths and secrets).
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::NotFound => {
                "Playback runtime not found. Keep the Nuvio application and its complete runtime together."
            }
            Self::Unreadable => {
                "The playback runtime could not be loaded. A dependency may be missing or incompatible. Keep the complete application runtime together."
            }
            Self::AmbiguousBundle => {
                "Multiple playback runtime files are present. Restore the complete, matching Nuvio runtime rather than mixing DLLs."
            }
            Self::Incompatible => {
                "The playback runtime is incompatible: a required libmpv function is missing. Restore the matching complete runtime."
            }
            Self::IncompatibleAbi => {
                "The playback runtime uses an incompatible libmpv client API version. Nuvio requires client API major version 2. Restore the matching complete runtime."
            }
            Self::ExecutableLocation => {
                "Nuvio could not determine its application directory. Restart it from its installed location."
            }
            Self::InvalidOverride => {
                "The explicitly configured debug playback runtime is invalid. Use a valid absolute library path."
            }
            Self::AlreadyLoadedDifferent => {
                "The playback runtime changed after it was loaded. Restart Nuvio with the complete matching runtime."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Presence {
    Missing,
    File,
    Unusable,
}

fn presence(path: &Path) -> Presence {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                // FILE_ATTRIBUTE_REPARSE_POINT: don't treat a redirected DLL
                // as an ordinary bundled file.
                if meta.file_attributes() & 0x400 != 0 {
                    return Presence::Unusable;
                }
            }
            Presence::File
        }
        Ok(_) => Presence::Unusable,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Presence::Missing,
        Err(_) => Presence::Unusable,
    }
}

pub(super) struct RuntimeChoice {
    path: PathBuf,
    origin: RuntimeOrigin,
}

impl fmt::Debug for RuntimeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeChoice")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl RuntimeChoice {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// The process-wide shared API reuses its first successfully loaded path.
    /// Never report a newly selected path as loaded unless it actually matches.
    pub(super) fn verify_loaded(
        &self,
        loaded: &Path,
        required_render_exports: bool,
        client_api_major: u32,
    ) -> Result<(), RuntimeError> {
        if loaded != self.path {
            Err(RuntimeError::AlreadyLoadedDifferent)
        } else if client_api_major != 2 {
            Err(RuntimeError::IncompatibleAbi)
        } else if !required_render_exports {
            Err(RuntimeError::Incompatible)
        } else {
            Ok(())
        }
    }
}

fn choose_with(
    executable: &Path,
    developer: &Path,
    debug_override: Option<&Path>,
    allow_debug_override: bool,
    mut inspect: impl FnMut(&Path) -> Presence,
) -> Result<RuntimeChoice, RuntimeError> {
    let choose = |path: PathBuf, origin| Ok(RuntimeChoice { path, origin });
    // Debug opt-in is the existing deliberate override. A present but invalid
    // override must fail, not unexpectedly load another runtime. Release calls
    // ignore it completely, even if an environment variable was planted.
    if let Some(path) = debug_override.filter(|p| allow_debug_override && !p.as_os_str().is_empty()) {
        if !path.is_absolute() {
            return Err(RuntimeError::InvalidOverride);
        }
        return match inspect(path) {
            Presence::File => choose(path.to_owned(), RuntimeOrigin::DebugOverride),
            Presence::Missing => Err(RuntimeError::InvalidOverride),
            Presence::Unusable => Err(RuntimeError::Unreadable),
        };
    }

    let dir = executable
        .parent()
        .filter(|d| executable.is_absolute() && executable.file_name().is_some() && d.is_absolute())
        .ok_or(RuntimeError::ExecutableLocation)?;
    let primary = dir.join(PRIMARY);
    let alias = dir.join(ALIAS);
    match (inspect(&primary), inspect(&alias)) {
        (Presence::Missing, Presence::Missing) => {}
        (Presence::File, Presence::Missing) => return choose(primary, RuntimeOrigin::Adjacent),
        (Presence::Missing, Presence::File) => return choose(alias, RuntimeOrigin::Adjacent),
        (Presence::Unusable, Presence::Missing) | (Presence::Missing, Presence::Unusable) => {
            return Err(RuntimeError::Unreadable);
        }
        _ => return Err(RuntimeError::AmbiguousBundle),
    }
    // A known absolute developer fallback only when no bundled runtime exists.
    // The Windows public entry point supplies this constant, never PATH.
    if !developer.is_absolute() {
        return Err(RuntimeError::ExecutableLocation);
    }
    match inspect(developer) {
        Presence::File => choose(developer.to_owned(), RuntimeOrigin::Developer),
        Presence::Missing => Err(RuntimeError::NotFound),
        Presence::Unusable => Err(RuntimeError::Unreadable),
    }
}

#[cfg(windows)]
pub(super) fn choose(
    executable: &Path,
    debug_override: Option<&Path>,
) -> Result<RuntimeChoice, RuntimeError> {
    choose_with(
        executable,
        Path::new(r"C:\msys64\ucrt64\bin\libmpv-2.dll"),
        debug_override,
        cfg!(debug_assertions),
        presence,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicU64, Ordering},
    };
    #[cfg(windows)]
    const ROOT: &str = r"C:\synthetic";
    #[cfg(not(windows))]
    const ROOT: &str = "/synthetic";
    fn path(name: &str) -> PathBuf {
        Path::new(ROOT).join(name)
    }

    fn simulated(
        entries: &[(&str, Presence)],
        override_path: Option<&Path>,
        debug: bool,
    ) -> (Result<RuntimeChoice, RuntimeError>, Vec<PathBuf>) {
        let map: BTreeMap<_, _> = entries.iter().map(|(name, state)| (path(name), *state)).collect();
        let mut probes = vec![];
        let answer = choose_with(
            &path("app.exe"),
            &path("dev/libmpv-2.dll"),
            override_path,
            debug,
            |candidate| {
                probes.push(candidate.to_owned());
                map.get(candidate).copied().unwrap_or(Presence::Missing)
            },
        );
        (answer, probes)
    }

    #[test]
    fn exact_adjacent_choices_never_touch_developer() {
        for name in [PRIMARY, ALIAS] {
            let (answer, probes) = simulated(
                &[(name, Presence::File), ("dev/libmpv-2.dll", Presence::File)],
                None,
                false,
            );
            let chosen = answer.unwrap();
            assert_eq!(chosen.path(), path(name));
            assert_eq!(chosen.origin, RuntimeOrigin::Adjacent);
            assert_eq!(probes, [path(PRIMARY), path(ALIAS)]);
        }
    }

    #[test]
    fn bundled_problem_never_defaults_to_other_runtime() {
        for (files, expected) in [
            (
                vec![(PRIMARY, Presence::File), (ALIAS, Presence::File)],
                RuntimeError::AmbiguousBundle,
            ),
            (
                vec![(PRIMARY, Presence::File), (ALIAS, Presence::Unusable)],
                RuntimeError::AmbiguousBundle,
            ),
            (vec![(PRIMARY, Presence::Unusable)], RuntimeError::Unreadable),
            (vec![(ALIAS, Presence::Unusable)], RuntimeError::Unreadable),
        ] {
            let mut entries = files;
            entries.push(("dev/libmpv-2.dll", Presence::File));
            let (answer, probes) = simulated(&entries, None, false);
            assert_eq!(answer.unwrap_err(), expected);
            assert_eq!(probes, [path(PRIMARY), path(ALIAS)]);
        }
    }

    #[test]
    fn fallback_only_when_both_absent() {
        for (state, expected) in [
            (Presence::File, None),
            (Presence::Missing, Some(RuntimeError::NotFound)),
            (Presence::Unusable, Some(RuntimeError::Unreadable)),
        ] {
            let (answer, probes) = simulated(&[("dev/libmpv-2.dll", state)], None, false);
            assert_eq!(probes, [path(PRIMARY), path(ALIAS), path("dev/libmpv-2.dll")]);
            if let Some(expected) = expected {
                assert_eq!(answer.unwrap_err(), expected);
            } else {
                let found = answer.unwrap();
                assert_eq!(found.path(), path("dev/libmpv-2.dll"));
                assert_eq!(found.origin, RuntimeOrigin::Developer);
            }
        }
    }

    #[test]
    fn debug_override_explicit_no_silent_fallback_and_release_ignores() {
        let override_path = path("debug/chosen.dll");
        let files = [(PRIMARY, Presence::File), ("debug/chosen.dll", Presence::File)];
        let (choice, probes) = simulated(&files, Some(&override_path), true);
        let choice = choice.unwrap();
        assert_eq!(choice.origin, RuntimeOrigin::DebugOverride);
        assert_eq!(probes, std::slice::from_ref(&override_path));
        let (choice, probes) = simulated(&files, Some(&override_path), false);
        assert_eq!(choice.unwrap().path(), path(PRIMARY));
        assert_eq!(probes, [path(PRIMARY), path(ALIAS)]);
        let (answer, probes) = simulated(&files, Some(Path::new("mpv-2.dll")), true);
        assert_eq!(answer.unwrap_err(), RuntimeError::InvalidOverride);
        assert!(probes.is_empty());
        let (answer, probes) = simulated(&[(PRIMARY, Presence::File)], Some(&override_path), true);
        assert_eq!(answer.unwrap_err(), RuntimeError::InvalidOverride);
        assert_eq!(probes, [override_path]);
    }

    #[test]
    fn cached_library_identity_required_and_missing_render_export_classified() {
        let (choice, _) = simulated(&[(PRIMARY, Presence::File)], None, false);
        let choice = choice.unwrap();
        assert_eq!(choice.verify_loaded(&path(PRIMARY), true, 2), Ok(()));
        assert_eq!(
            choice.verify_loaded(&path(ALIAS), true, 2),
            Err(RuntimeError::AlreadyLoadedDifferent)
        );
        assert_eq!(
            choice.verify_loaded(&path(PRIMARY), false, 2),
            Err(RuntimeError::Incompatible)
        );
    }

    #[test]
    fn rejects_other_abi_major_versions_without_minor_pin() {
        let (choice, _) = simulated(&[(PRIMARY, Presence::File)], None, false);
        let choice = choice.unwrap();
        for major in [0, 1, 3, u32::MAX] {
            assert_eq!(
                choice.verify_loaded(&path(PRIMARY), true, major),
                Err(RuntimeError::IncompatibleAbi)
            );
            assert_eq!(
                choice.verify_loaded(&path(PRIMARY), false, major),
                Err(RuntimeError::IncompatibleAbi)
            );
        }
        // Only major is passed, deliberately accepting any minor of major 2.
        assert_eq!(choice.verify_loaded(&path(PRIMARY), true, 2), Ok(()));
        assert_eq!(
            choice.verify_loaded(&path(ALIAS), true, 3),
            Err(RuntimeError::AlreadyLoadedDifferent)
        );
        assert_ne!(
            RuntimeError::IncompatibleAbi.message(),
            RuntimeError::Incompatible.message()
        );
        assert_ne!(
            RuntimeError::IncompatibleAbi.message(),
            RuntimeError::Unreadable.message()
        );
    }

    #[test]
    fn does_not_guess_relative_application_or_developer_paths() {
        assert_eq!(
            choose_with(
                Path::new("app.exe"),
                &path("dev/libmpv-2.dll"),
                None,
                false,
                |_| panic!("no probe")
            )
            .unwrap_err(),
            RuntimeError::ExecutableLocation
        );
        assert_eq!(
            choose_with(&path("app.exe"), Path::new("libmpv-2.dll"), None, false, |_| {
                Presence::Missing
            })
            .unwrap_err(),
            RuntimeError::ExecutableLocation
        );
    }

    #[test]
    fn filesystem_classification_without_loading() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "gpui-runtime-labels-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Clean(base.clone());
        let app = base.join("app.exe");
        let primary = base.join(PRIMARY);
        let developer = base.join("dev.dll");
        assert_eq!(presence(&primary), Presence::Missing);
        fs::write(&primary, b"synthetic path label, never a library").unwrap();
        assert_eq!(presence(&primary), Presence::File);
        let result = choose_with(&app, &developer, None, false, presence).unwrap();
        assert_eq!(result.path(), primary);
        assert!(!format!("{result:?}").contains("gpui-runtime-labels"));
        fs::remove_file(&primary).unwrap();
        fs::create_dir(&primary).unwrap();
        fs::write(&developer, b"unused path label").unwrap();
        assert_eq!(
            choose_with(&app, &developer, None, false, presence).unwrap_err(),
            RuntimeError::Unreadable
        );
        #[cfg(unix)]
        {
            let alias = base.join(ALIAS);
            std::os::unix::fs::symlink(&developer, &alias).unwrap();
            assert_eq!(presence(&alias), Presence::Unusable);
        }
        for error in [
            RuntimeError::NotFound,
            RuntimeError::Unreadable,
            RuntimeError::AmbiguousBundle,
            RuntimeError::Incompatible,
            RuntimeError::IncompatibleAbi,
            RuntimeError::ExecutableLocation,
            RuntimeError::InvalidOverride,
            RuntimeError::AlreadyLoadedDifferent,
        ] {
            assert!(!error.message().contains("gpui-runtime-labels"));
            assert!(!error.message().contains("http"));
        }
    }
}
