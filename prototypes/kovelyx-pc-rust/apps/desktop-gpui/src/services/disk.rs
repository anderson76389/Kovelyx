//! Disposable profile caches. Never serialize a catalog manifest, provider settings,
//! or embedded playback streams. Only digests of request keys reach the filesystem.
use super::{Data, now, performance::MIB};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

pub(super) const DAY: i64 = 86_400_000;
const LIMIT: u64 = 4 * MIB;

#[derive(Default)]
struct Writer {
    epoch: AtomicU64,
    // Count replacements under the write lock. Scan only on the first
    // write or when the budget is reached, never once per Home row.
    lock: Mutex<Option<u64>>,
}

#[derive(Clone)]
pub(super) struct Folder {
    path: PathBuf,
    budget: u64,
    writer: Arc<Writer>,
}

#[derive(Clone)]
pub(super) struct File {
    folder: Folder,
    path: PathBuf,
    epoch: u64,
}

#[derive(Clone)]
pub(super) struct Disk {
    pub metadata: Folder,
    pub catalogs: Folder,
}
impl Disk {
    pub fn same_profile(&self, other: &Self) -> bool {
        self.catalogs.path == other.catalogs.path
    }

    pub fn new(dir: &Path, profile: i32, id: &str) -> Self {
        let root = dir.join(format!("home-{profile}-{}", key(id)));
        let folder = |name: &str, budget| Folder {
            path: root.join(name),
            budget,
            writer: Arc::default(),
        };
        Self {
            metadata: folder("metadata", 128 * MIB),
            catalogs: folder("catalogs", 64 * MIB),
        }
    }
}

pub(super) fn key(input: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(input))
}

impl Folder {
    pub fn file(&self, scope: impl AsRef<[u8]>) -> File {
        File {
            folder: self.clone(),
            path: self.path.join(format!("{}.json", key(scope))),
            epoch: self.writer.epoch.load(Ordering::Acquire),
        }
    }
    fn entries(&self) -> io::Result<Vec<(std::time::SystemTime, u64, PathBuf)>> {
        let mut files = Vec::new();
        if !self.path.exists() {
            return Ok(files);
        }
        for e in fs::read_dir(&self.path)? {
            let e = e?;
            if e.path().extension().is_some_and(|x| x == "json")
                && let Ok(meta) = e.metadata()
            {
                files.push((
                    meta.modified().unwrap_or(std::time::UNIX_EPOCH),
                    meta.len(),
                    e.path(),
                ));
            }
        }
        Ok(files)
    }
    fn prune(&self) -> io::Result<u64> {
        let mut files = self.entries()?;
        let mut bytes = files.iter().map(|f| f.1).sum::<u64>();
        if bytes <= self.budget {
            return Ok(bytes);
        }
        files.sort_unstable();
        for (_, len, path) in files {
            if bytes <= self.budget * 9 / 10 {
                break;
            }
            if fs::remove_file(path).is_ok() {
                bytes -= len;
            }
        }
        Ok(bytes)
    }
    pub fn bytes(&self) -> u64 {
        self.entries().unwrap_or_default().iter().map(|f| f.1).sum()
    }
    pub fn clear(&self) -> io::Result<()> {
        let mut size = self.writer.lock.lock().unwrap_or_else(PoisonError::into_inner);
        *size = None;
        self.writer.epoch.fetch_add(1, Ordering::Release);
        for (_, _, path) in self.entries()? {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

impl File {
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }
    pub fn read<T: DeserializeOwned>(&self) -> Option<(i64, T)> {
        let mut bytes = Vec::new();
        fs::File::open(&self.path)
            .ok()?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        let (at, value) = serde_json::from_slice::<(i64, T)>(&bytes).ok()?;
        (at > 0 && at <= now()).then_some((at, value))
    }
    pub fn metadata<T: DeserializeOwned>(&self) -> Option<(T, bool)> {
        let (at, value) = self.read()?;
        let age = now().saturating_sub(at);
        (age < 7 * DAY).then_some((value, age >= DAY))
    }
    pub fn write(&self, at: i64, value: &impl Serialize) -> io::Result<()> {
        let bytes = serde_json::to_vec(&(at, value))?;
        if bytes.len() as u64 > LIMIT {
            return Ok(());
        }
        let folder = &self.folder;
        let mut size = folder.writer.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if self.epoch != folder.writer.epoch.load(Ordering::Acquire) {
            return Ok(());
        }
        fs::create_dir_all(&folder.path)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&folder.path)?;
        tmp.write_all(&bytes)?;
        let previous = self.path.metadata().map_or(0, |m| m.len());
        tmp.persist(&self.path)?;
        let next = size.map(|n| n.saturating_sub(previous) + bytes.len() as u64);
        *size = match next {
            Some(n) if n <= folder.budget => Some(n),
            _ => Some(folder.prune()?),
        };
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Sizes {
    pub images: u64,
    pub catalogs: u64,
    pub metadata: u64,
}

#[derive(Clone, Copy)]
pub(crate) enum Clear {
    Images,
    Catalogs,
    Metadata,
    All,
}

impl Data {
    pub(crate) fn cache_sizes(&self) -> Sizes {
        let mut sizes = Sizes::default();
        if let Some(cache) = &self.images {
            sizes.images = cache.stats().0;
            sizes.catalogs = cache
                .dir()
                .join(format!("home-hero-{}.json", self.profile))
                .metadata()
                .map_or(0, |m| m.len());
        }
        if let Some(disk) = &self.disk {
            sizes.catalogs += disk.catalogs.bytes();
            sizes.metadata = disk.metadata.bytes();
        }
        sizes
    }
    pub(crate) fn clear_cache(&self, what: Clear) -> io::Result<()> {
        if matches!(what, Clear::Images | Clear::All)
            && let Some(cache) = &self.images
        {
            cache.clear_images()?;
        }
        if matches!(what, Clear::Catalogs | Clear::All) {
            if let Some(disk) = &self.disk {
                disk.catalogs.clear()?;
            }
            if let Some(cache) = &self.images {
                let hero = cache.dir().join(format!("home-hero-{}.json", self.profile));
                if let Err(e) = fs::remove_file(hero)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    return Err(e);
                }
            }
        }
        if matches!(what, Clear::Metadata | Clear::All) {
            if let Some(disk) = &self.disk {
                disk.metadata.clear()?;
            }
            self.titles.clear();
            self.tracking().clear_external_ratings();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacing_a_file_only_charges_the_latest_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut folder = Disk::new(dir.path(), 1, "one").metadata;
        folder.budget = 100;
        for _ in 0..10 {
            folder.file("same").write(now(), &"a".repeat(40)).unwrap();
        }
        assert!(folder.file("same").exists());
        folder.file("another").write(now(), &"b".repeat(40)).unwrap();
        assert!(folder.bytes() <= folder.budget);
    }

    #[test]
    fn stale_metadata_has_a_grace_period_and_respects_clearing() {
        let dir = tempfile::tempdir().unwrap();
        let disk = Disk::new(dir.path(), 1, "user");
        let f = disk.metadata.file("test-key-secret");
        assert!(!f.path.to_string_lossy().contains("secret"));
        f.write(now(), &1).unwrap();
        assert_eq!(f.metadata::<i32>(), Some((1, false)));
        f.write(now() - DAY, &2).unwrap();
        assert_eq!(f.metadata::<i32>(), Some((2, true)));
        assert!(
            Disk::new(dir.path(), 1, "other")
                .metadata
                .file("test-key-secret")
                .read::<i32>()
                .is_none()
        );
        f.write(now() - 7 * DAY, &3).unwrap();
        assert_eq!(f.metadata::<i32>(), None);
        disk.metadata.clear().unwrap();
        f.write(now(), &4).unwrap();
        assert_eq!(disk.metadata.bytes(), 0);
    }
}
