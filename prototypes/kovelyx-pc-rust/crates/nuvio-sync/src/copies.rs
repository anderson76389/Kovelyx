//! A build for a test can keep what the account had when it first read it: one file for each answer,
//! in the data folder, to put the account back by hand if the build damages it. Sessions, service
//! keys and the sign-ins of media servers are left out.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

const LEFT_OUT: [&str; 2] = ["provider_credentials", "media_servers"];

/// The file for a request, if its answer is one to keep.
fn name(path: &str, params: Option<&Value>) -> Option<String> {
    let (what, query) = path.split_once('?').unwrap_or((path, ""));
    let what = what.strip_prefix("rpc/").unwrap_or(what);
    let reads = what.starts_with("sync_pull_") || matches!(what, "addons" | "plugins");
    if !reads || what.contains(['/', '\\', '.']) || LEFT_OUT.iter().any(|part| what.contains(part)) {
        return None;
    }
    let mut asked = Sha256::new();
    asked.update(query);
    asked.update(params.map(Value::to_string).unwrap_or_default());
    let asked: String = asked.finalize().iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    Some(format!("{what}-{asked}.json"))
}

/// Keeps the first answer to each request, and no later one.
pub(crate) fn keep(
    folder: &Path,
    path: &str,
    params: Option<&Value>,
    answer: &str,
) -> std::io::Result<()> {
    let Some(name) = name(path, params) else {
        return Ok(());
    };
    let file = folder.join(name);
    if file.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    std::fs::write(&file, answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_first_answers_without_secrets_are_kept() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("copy");
        let (one, two) = (json!({"p_profile_id": 1}), json!({"p_profile_id": 2}));
        let keep = |path, params, answer| keep(&folder, path, params, answer).unwrap();
        keep("rpc/sync_pull_collections", Some(&one), "first");
        keep("rpc/sync_pull_collections", Some(&one), "second");
        keep("rpc/sync_pull_collections", Some(&two), "other");
        keep("addons?select=url&profile_id=eq.1", None, "addons");
        for path in [
            "rpc/sync_pull_provider_credentials",
            "rpc/sync_pull_media_servers",
            "rpc/sync_push_addons",
        ] {
            keep(path, Some(&one), "never");
        }
        let mut kept: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|file| std::fs::read_to_string(file.unwrap().path()).unwrap())
            .collect();
        kept.sort();
        assert_eq!(kept, ["addons", "first", "other"]);
    }
}
