//! Changes of the library in use, and of the lists a title is in.
use crate::services::{Data, Result};
use nuvio_core::library::{LibraryItem, TrackingListStatus};
use nuvio_gpui_tracking::REMOVAL_CONFIRMATION_REQUIRED;
pub(crate) use nuvio_gpui_tracking::{
    Lists,
    library_membership::{LibraryListTab, MembershipResolution},
};
pub(crate) use nuvio_trackers::tracking::LibrarySourceMode;

#[derive(Clone)]
pub(crate) enum Change {
    Save(Box<LibraryItem>),
    Remove(Box<LibraryItem>),
    SetLists(Box<LibraryItem>, Lists),
    /// Takes the title out of the list it is shown in, or out of Nuvio's own library.
    Leave(Box<LibraryItem>, String),
}
impl Change {
    pub(crate) fn item(&self) -> &LibraryItem {
        match self {
            Self::Save(item) | Self::Remove(item) | Self::SetLists(item, _) | Self::Leave(item, _) => item,
        }
    }
}

/// The library in use as its page shows it.
#[derive(Clone, Default)]
pub(crate) struct Shelves {
    pub(crate) source: LibrarySourceMode,
    /// The lists that have titles: Nuvio's statuses, or those of the service.
    pub(crate) lists: Vec<List>,
    pub(crate) loaded: bool,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
}
#[derive(Clone)]
pub(crate) struct List {
    pub(crate) key: String,
    /// The name the service gave it.
    pub(crate) title: String,
    pub(crate) items: Vec<LibraryItem>,
}

/// `localLibraryStatusSections`: a title without a status is planned.
fn by_status(mut items: Vec<LibraryItem>) -> Vec<List> {
    items.sort_by_key(|item| std::cmp::Reverse(item.saved_at_epoch_ms));
    let status = |item: &LibraryItem| item.status.unwrap_or(TrackingListStatus::PlanToWatch);
    let lists = TrackingListStatus::ALL.into_iter().map(|one| List {
        key: format!("local:status:{}", one.wire_value()),
        title: String::new(),
        items: items.iter().filter(|item| status(item) == one).cloned().collect(),
    });
    lists.filter(|list| !list.items.is_empty()).collect()
}

/// What a service did with a change besides following it.
#[derive(Default)]
pub(crate) struct Changed {
    pub(crate) rewrites: Vec<MembershipResolution>,
    /// The status a title new to Nuvio's library starts with.
    pub(crate) status: Option<&'static str>,
    /// Whether the title is in the library now, when it was not like that before.
    pub(crate) saved: Option<bool>,
}

pub(crate) enum Refused {
    /// This service would forget more than the membership, so it has to be asked for.
    Confirm(String),
    Failed(String),
}
impl From<String> for Refused {
    fn from(why: String) -> Self {
        match why.split_once(REMOVAL_CONFIRMATION_REQUIRED) {
            Some((_, service)) => Self::Confirm(service.trim().to_owned()),
            None => Self::Failed(why),
        }
    }
}

impl Data {
    /// Whether a title is in the library in use, wherever that is kept.
    pub(crate) fn is_saved(&self, kind: &str, id: &str) -> Result<bool> {
        self.tracking().is_saved(kind, id)
    }

    /// Whether that is Nuvio's own library.
    pub(crate) fn keeps_library(&self) -> bool {
        self.tracking().library_source() == LibrarySourceMode::Local
    }

    /// `confirmed` names the services that may forget more than the membership.
    pub(crate) async fn change_library(
        &self,
        change: Change,
        confirmed: &[String],
    ) -> std::result::Result<Changed, Refused> {
        let tracking = self.tracking();
        let (kind, id) = (change.item().kind.clone(), change.item().id.clone());
        let before = tracking.is_saved(&kind, &id)?;
        let mut changed = Changed::default();
        match change {
            Change::Save(item) => {
                let saved = tracking.save(*item, confirmed).await?;
                (changed.rewrites, changed.status) = (saved.rewrites, saved.status);
            }
            Change::Remove(item) => tracking.unsave(&item.kind, &item.id, confirmed).await?,
            Change::SetLists(item, lists) => {
                changed.rewrites = tracking.set_lists(&item, &lists, confirmed).await?;
            }
            Change::Leave(item, _) if self.keeps_library() => {
                tracking.unsave(&item.kind, &item.id, confirmed).await?
            }
            Change::Leave(item, list) => tracking.leave_list(&item, &list, confirmed).await?,
        }
        self.show_saved_posters();
        changed.saved = Some(tracking.is_saved(&kind, &id)?).filter(|after| *after != before);
        Ok(changed)
    }

    /// The library in use, one list after the other. A service that is still being asked says so.
    pub(crate) fn shelves(&self) -> Result<Shelves> {
        let shelves = match self.tracking().remote_library() {
            Some(library) => Shelves {
                source: library.source,
                lists: library
                    .sections
                    .into_iter()
                    .map(|list| List {
                        key: list.key,
                        title: list.title,
                        items: list.items,
                    })
                    .collect(),
                loaded: library.loaded,
                loading: library.loading,
                error: library.error,
            },
            None => Shelves {
                lists: by_status(self.db.load_library(self.profile).map_err(|e| e.to_string())?),
                loaded: true,
                ..Shelves::default()
            },
        };
        self.show_saved_posters();
        Ok(shelves)
    }

    /// The titles of the library in use.
    #[cfg(test)]
    pub(crate) fn library(&self) -> Result<Vec<LibraryItem>> {
        let items = match self.tracking().remote_library() {
            Some(library) => library.items,
            None => self.db.load_library(self.profile).map_err(|e| e.to_string())?,
        };
        self.show_saved_posters();
        Ok(items)
    }
    /// Which posters carry the mark of a saved title.
    pub(crate) fn show_saved_posters(&self) {
        // The posters are drawn with the ones before until all of these are there.
        let keys = self.tracking().saved_keys();
        if let Ok(mut membership) = self.poster_membership.write() {
            *membership = keys;
        }
    }
    pub(crate) fn poster_in_library(&self, kind: &str, id: &str) -> bool {
        self.poster_membership.read().is_ok_and(|membership| {
            membership.contains(&format!("{}|{}", kind.to_lowercase(), id.to_lowercase()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_own_library_is_listed_by_status_with_the_newest_first() {
        let item = |id: &str, saved_at_epoch_ms, status| LibraryItem {
            id: id.into(),
            saved_at_epoch_ms,
            status,
            ..LibraryItem::default()
        };
        let lists = by_status(vec![
            item("old", 1, None),
            item("seen", 2, Some(TrackingListStatus::Completed)),
            item("new", 3, Some(TrackingListStatus::PlanToWatch)),
        ]);
        let shown: Vec<_> = lists
            .iter()
            .map(|list| {
                let ids: Vec<_> = list.items.iter().map(|item| item.id.as_str()).collect();
                (list.key.as_str(), ids)
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("local:status:plantowatch", vec!["new", "old"]),
                ("local:status:completed", vec!["seen"]),
            ]
        );
    }
}
