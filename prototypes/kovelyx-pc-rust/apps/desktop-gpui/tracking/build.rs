//! The commit that the first line of the log names (`logging.rs`), as the fallback app's build script
//! finds it: what the builder says, else Git's short id, else nothing.
use std::{path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

fn main() {
    println!("cargo:rerun-if-env-changed=NUVIO_BUILD_COMMIT");
    let said = std::env::var("NUVIO_BUILD_COMMIT").ok();
    let said = said.filter(|commit| !commit.trim().is_empty());
    let commit = said.or_else(|| git(&["rev-parse", "--short=8", "HEAD"]));
    // A worktree has its own `HEAD`, and the branches are in the shared folder. Watching a file that
    // is not there would run this on every build.
    let place = |name: &str| git(&["rev-parse", "--path-format=absolute", "--git-path", name]);
    let branch = git(&["symbolic-ref", "-q", "HEAD"]).and_then(|name| place(&name));
    for file in [place("HEAD"), branch, place("packed-refs")].into_iter().flatten() {
        if Path::new(&file).is_file() {
            println!("cargo:rerun-if-changed={file}");
        }
    }
    let named = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.');
    let commit: String = commit.unwrap_or_default().chars().filter(named).take(40).collect();
    println!("cargo:rustc-env=NUVIO_BUILD_COMMIT={commit}");
}
