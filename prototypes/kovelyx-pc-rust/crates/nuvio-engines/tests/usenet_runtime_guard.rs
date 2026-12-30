//! Guard for the startup crash of 975d3076. The Usenet code is called from window events on the GUI
//! thread, which has no Tokio runtime, so it spawns on the runtime handle it was given and never on
//! the ambient runtime of the calling thread.

use std::path::Path;

/// Spawning on the ambient runtime: panics with "there is no reactor running" outside one.
const AMBIENT: &[&str] = &["tokio::spawn", "task::spawn", "Handle::current"];

fn ambient(line: &str) -> bool {
    let code = line.trim_start();
    !code.starts_with("//") && AMBIENT.iter().any(|call| code.contains(call))
}

fn scan(dir: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("the Usenet sources") {
        let path = entry.expect("a source entry").path();
        if path.is_dir() {
            scan(&path, found);
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a Usenet source");
        let lines: Vec<&str> = text.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            // A file's unit tests come last and run inside their own runtime.
            if line.trim() == "#[cfg(test)]"
                && lines
                    .get(index + 1)
                    .is_some_and(|next| next.trim_start().starts_with("mod "))
            {
                break;
            }
            if ambient(line) {
                found.push(format!("{}:{}: {}", path.display(), index + 1, line.trim()));
            }
        }
    }
}

#[test]
fn the_usenet_code_never_spawns_on_the_ambient_runtime() {
    assert!(ambient("        tokio::spawn(async move {"));
    assert!(ambient("    let started = tokio::task::spawn_blocking(move || {"));
    assert!(!ambient("        self.runtime.spawn(task)"));
    assert!(!ambient("    // tokio::spawn would panic here"));

    let mut found = Vec::new();
    scan(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("usenet"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "spawn on the stored runtime handle instead:\n{}",
        found.join("\n")
    );
}
