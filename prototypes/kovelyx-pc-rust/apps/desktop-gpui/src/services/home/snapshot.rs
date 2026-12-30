//! Store the contents of each enabled Home catalog. The selected profile always
//! supplies the live manifest, shelf order, title and release filter.
use super::{Data, Definition, Loaded, MetaPreview, ROW_PAGES, Rail};
use crate::services::{disk, media_servers};
use std::{collections::HashMap, sync::Arc};

#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    items: Vec<MetaPreview>,
    first: usize,
    pages: u8,
    more: bool,
    skip: u32,
    genre: Option<String>,
}

impl Data {
    pub(crate) fn change_snapshots(&self, rows: Vec<(Definition, Loaded)>) -> std::io::Result<()> {
        if !self.performance.instant {
            if let Some(disk) = &self.disk {
                disk.catalogs.clear()?;
            }
        } else {
            for (def, row) in rows {
                if let Some(file) = self.snapshot_file(&def) {
                    row.persist(&file);
                }
            }
        }
        Ok(())
    }

    pub(super) fn snapshot_file(&self, def: &Definition) -> Option<disk::File> {
        if !self.performance.instant || media_servers::home::connection(&def.catalog).is_some() {
            return None;
        }
        Some(
            self.disk
                .as_ref()?
                .catalogs
                .file(format!("{}/{}", self.addon_profile, def.id)),
        )
    }

    pub(crate) fn snapshots(&self, defs: &[Definition]) -> HashMap<Arc<str>, Loaded> {
        defs.iter()
            .filter_map(|def| {
                let (at, saved) = self.snapshot_file(def)?.read::<Snapshot>()?;
                if saved.first > saved.items.len() || !(1..=ROW_PAGES).contains(&saved.pages) {
                    return None;
                }
                let rail = Rail {
                    catalog: def.catalog.clone(),
                    query: String::new(),
                    genre: saved.genre,
                    items: saved.items,
                    more: saved.more,
                    skip: saved.skip,
                };
                Some((
                    def.id.clone(),
                    Loaded {
                        rail: Arc::new(rail),
                        pages: saved.pages,
                        first: saved.first,
                        at,
                    },
                ))
            })
            .collect()
    }
}

impl Loaded {
    pub(super) fn persist(&self, file: &disk::File) {
        let row = &self.rail;
        let snapshot = Snapshot {
            items: row.items.clone(),
            first: self.first,
            pages: self.pages,
            more: row.more,
            skip: row.skip,
            genre: row.genre.clone(),
        };
        let _ = file.write(self.at, &snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_restore_pages_with_current_manifest_and_require_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut data = Data::new(Arc::new(nuvio_storage::Database::open_in_memory().unwrap()), 1, 1).unwrap();
        data.disk = Some(disk::Disk::new(dir.path(), 1, "user"));
        let mut def = Definition {
            id: "catalog".into(),
            catalog: crate::services::Catalog::named("addon", "A", "test", "Test".into()),
            hero: true,
            shelf: true,
        };
        assert!(data.snapshot_file(&def).is_none());
        data.performance.instant = true;
        let rail = Rail {
            catalog: def.catalog.clone(),
            query: String::new(),
            genre: None,
            items: vec![MetaPreview::default(); 6],
            more: true,
            skip: 10,
        };
        let row = Loaded {
            rail: Arc::new(rail),
            first: 3,
            pages: 2,
            at: super::super::now(),
        };
        row.persist(&data.snapshot_file(&def).unwrap());
        def.catalog.entry.name = "Renamed".into();
        let from = data.snapshots(&[def.clone()]).remove("catalog").unwrap();
        assert_eq!(from.rail.catalog.entry.name, "Renamed");
        assert_eq!(
            (
                from.first,
                from.pages,
                from.at,
                from.rail.skip,
                from.rail.items.len()
            ),
            (3, 2, row.at, 10, 6)
        );
        def.id = "changed".into();
        assert!(data.snapshots(&[def]).is_empty());
        let disk = data.disk.as_ref().unwrap();
        disk.metadata
            .file("title")
            .write(super::super::now(), &1)
            .unwrap();
        data.performance.instant = false;
        data.change_snapshots(vec![]).unwrap();
        assert_eq!(disk.catalogs.bytes(), 0);
        assert!(disk.metadata.bytes() > 0);
    }
}
