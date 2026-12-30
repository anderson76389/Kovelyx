//! What the profiles of the account can look like: the avatars (`AvatarRepository`) and, when the
//! membership has them, the backgrounds of the profile picker (`ProfileBackgroundRepository`).
use super::{Result, err, membership};
use nuvio_core::paths::HostOs;
use nuvio_net::{HttpClient, ImageCache, NetConfig, target_guard::LocalTargetGuard};
use nuvio_storage::Database;
use nuvio_sync::{
    Accounts, NuvioProfile, ProfileState,
    membership::{CosmeticEntitlement, MemberAccess, ProfileBackgroundItem},
    normalized_avatar_url,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::mpsc::UnboundedSender;

const BACKGROUNDS: &str = "membership-profile-backgrounds";
const CATALOG: &str = "membership.backgrounds";
const PICTURES: u64 = 64 * 1024 * 1024;

/// The pictures for members are not public: they are kept as files.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Picture {
    Link(String),
    File(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    pub(crate) id: String,
    pub(crate) name: String,
    /// The colour behind an avatar.
    pub(crate) color: Option<String>,
    pub(crate) picture: Option<Picture>,
}

#[derive(Clone, Default)]
pub(crate) struct Looks {
    pub(crate) avatars: Vec<Look>,
    /// `None` when the membership does not have them.
    backgrounds: Option<Vec<Look>>,
    /// The last known membership can paint the picker but cannot unlock the editor.
    verified: bool,
    /// What the account is called for its membership.
    pub(crate) tier: Option<nuvio_sync::membership::MemberTier>,
    /// Pictures that need no profile to be open.
    pub(crate) images: Option<ImageCache>,
}

impl Looks {
    pub(crate) fn avatar(&self, id: Option<&str>) -> Option<&Look> {
        let id = id?;
        self.avatars.iter().find(|avatar| avatar.id == id)
    }
    /// `profileAvatarImageUrl`: the profile's own picture goes before the catalog's.
    pub(crate) fn picture(&self, profile: &NuvioProfile) -> Option<Picture> {
        let own = normalized_avatar_url(profile.avatar_url.as_deref()).map(Picture::Link);
        own.or_else(|| self.avatar(profile.avatar_id.as_deref())?.picture.clone())
    }
    /// `resolveProfileBackground`.
    pub(crate) fn background(&self, profile: &NuvioProfile) -> Option<Picture> {
        if own_background(profile) {
            return normalized_avatar_url(profile.profile_background_url.as_deref()).map(Picture::Link);
        }
        let backgrounds = self.backgrounds.as_ref()?;
        let named = |value: &Option<String>| {
            let value = value.as_deref().map(str::trim);
            value.filter(|value| !value.is_empty()).map(str::to_owned)
        };
        if let Some(own) = named(&profile.profile_background_url) {
            return Some(Picture::Link(own));
        }
        let id = named(&profile.profile_background_id)?;
        backgrounds.iter().find(|look| look.id == id)?.picture.clone()
    }

    pub(crate) fn has_background_access(&self) -> bool {
        self.backgrounds.is_some()
    }

    pub(crate) fn editable_backgrounds(&self) -> Option<&[Look]> {
        self.backgrounds.as_deref().filter(|_| self.verified)
    }

    /// Snapshot before session renewal takes the account lock. The file lookup and
    /// decode run alongside renewal, never on the startup path.
    pub(crate) async fn snapshot(accounts: &Accounts) -> Option<(Database, ProfileState)> {
        let user = accounts.current_user().await.filter(|u| !u.is_anonymous)?;
        let db = accounts
            .with_account_data(&user, Database::session_handle)
            .await
            .ok()?;
        let state = accounts.profile_state().await.ok()?;
        Some((db, state))
    }

    /// Resolve file paths for the picker on the worker. Only the active picture
    /// is decoded at launch. Hovering can use the others even while offline.
    pub(crate) fn cached(db: &Database, state: &ProfileState) -> Self {
        Self::cached_in(db, &state.profiles, folder().ok().as_deref())
    }

    fn cached_in(db: &Database, profiles: &[NuvioProfile], dir: Option<&Path>) -> Self {
        let access = membership::known(db);
        let mut looks = Self {
            tier: access.tier,
            ..Self::default()
        };
        if !access.includes(CosmeticEntitlement::ProfileBackgrounds) {
            return looks;
        }
        let backgrounds = looks.backgrounds.get_or_insert_default();
        let catalog = cached_catalog(db);
        for profile in profiles {
            if profile
                .profile_background_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty())
            {
                if looks.images.is_none() {
                    looks.images = images(&[]).ok();
                }
            } else if let Some(id) = profile.profile_background_id.as_deref().map(str::trim)
                && let Some(dir) = dir
                && !backgrounds.iter().any(|look| look.id == id)
                && let Some(look) = cached_background(catalog.as_deref(), dir, id)
            {
                backgrounds.push(look);
            }
        }
        looks
    }

    pub(crate) fn apply(&mut self, update: Update) {
        match update {
            Update::Access(access) => {
                self.verified = true;
                self.tier = access.tier;
                if access.includes(CosmeticEntitlement::ProfileBackgrounds) {
                    self.backgrounds.get_or_insert_default();
                } else {
                    self.backgrounds = None;
                }
                if !access.includes(CosmeticEntitlement::ProfileAvatars) {
                    self.avatars
                        .retain(|a| !matches!(a.picture, Some(Picture::File(_))));
                }
            }
            Update::Public(mut avatars, images) => {
                self.avatars
                    .retain(|a| matches!(a.picture, Some(Picture::File(_))));
                avatars.append(&mut self.avatars);
                self.avatars = avatars;
                if images.is_some() {
                    self.images = images;
                }
            }
            Update::Avatars(avatars) => {
                self.avatars
                    .retain(|a| !matches!(a.picture, Some(Picture::File(_))));
                self.avatars.extend(avatars);
            }
            Update::Selected(look) => {
                if let Some(backgrounds) = &mut self.backgrounds {
                    if let Some(old) = backgrounds.iter_mut().find(|old| old.id == look.id) {
                        *old = look;
                    } else {
                        backgrounds.push(look);
                    }
                }
            }
            Update::Backgrounds(mut backgrounds) => {
                if let Some(previous) = &mut self.backgrounds {
                    for look in &mut backgrounds {
                        if look.picture.is_none() {
                            look.picture = previous
                                .iter()
                                .find(|old| old.id == look.id)
                                .and_then(|old| old.picture.clone());
                        }
                    }
                    *previous = backgrounds;
                }
            }
        }
    }
}

pub(crate) enum Update {
    Access(MemberAccess),
    Public(Vec<Look>, Option<ImageCache>),
    Avatars(Vec<Look>),
    Selected(Look),
    Backgrounds(Vec<Look>),
}

/// The picker and the open profile share one refresh loop. Dropping the screen's
/// receiver also cancels in-flight catalog requests.
pub(crate) async fn follow(accounts: Arc<Accounts>, tx: UnboundedSender<Update>) {
    let public = async {
        if let Ok(avatars) = accounts.avatars(false).await {
            let avatars: Vec<_> = avatars
                .into_iter()
                .map(|avatar| Look {
                    id: avatar.id,
                    name: avatar.display_name,
                    color: avatar.bg_color,
                    picture: avatar.image_url.map(Picture::Link),
                })
                .collect();
            let images = images(&avatars).ok();
            let _ = tx.send(Update::Public(avatars, images));
        }
    };
    let member = async {
        let mut previous = None;
        loop {
            if let Some(access) = membership::verify(&accounts, false).await
                && previous.as_ref() != Some(&access)
            {
                let _ = tx.send(Update::Access(access.clone()));
                if let Ok(dir) = folder() {
                    tokio::join!(
                        backgrounds(&accounts, &dir, &access, &tx),
                        avatars(&accounts, &dir, &access, &tx)
                    );
                }
                previous = Some(access);
            }
            tokio::time::sleep(membership::VERIFIED_FOR).await;
        }
    };
    tokio::select! {
        _ = tx.closed() => (),
        _ = async { tokio::join!(public, member); } => (),
    }
}

async fn avatars(accounts: &Accounts, dir: &Path, access: &MemberAccess, tx: &UnboundedSender<Update>) {
    if !access.includes(CosmeticEntitlement::ProfileAvatars) {
        return;
    }
    let Ok(mut items) = accounts.get_member_profile_avatar_catalog().await else {
        return;
    };
    items.sort_by(|a, b| (&a.category, a.sort_order).cmp(&(&b.category, b.sort_order)));
    let mut avatars = Vec::new();
    for item in items {
        let asset = Asset {
            bucket: "membership-profile-avatars",
            path: &item.storage_path,
            id: &item.id,
            version: item.asset_version,
        };
        if let Some(picture) = asset.fetch(accounts, dir).await {
            avatars.push(Look {
                id: item.id,
                name: item.display_name,
                color: item.bg_color,
                picture: Some(picture),
            });
        }
    }
    let _ = tx.send(Update::Avatars(avatars));
}

async fn backgrounds(accounts: &Accounts, dir: &Path, access: &MemberAccess, tx: &UnboundedSender<Update>) {
    if !access.includes(CosmeticEntitlement::ProfileBackgrounds) {
        return;
    }
    let Some((db, state)) = Looks::snapshot(accounts).await else {
        return;
    };
    let Ok(items) = accounts.get_profile_background_catalog().await else {
        return;
    };
    if let Ok(saved) = serde_json::to_string(&items) {
        let _ = db.set_setting(CATALOG, &saved);
    }
    // Send each profile's choice as it arrives, ahead of the rest of the catalog.
    let selected = |id: &str| {
        state
            .profiles
            .iter()
            .any(|p| p.profile_background_id.as_deref().map(str::trim) == Some(id))
    };
    let items = items.into_iter().map(async |item| {
        let picture = background_asset(&item).fetch(accounts, dir).await;
        let look = Look {
            id: item.id,
            name: item.display_name,
            color: None,
            picture,
        };
        if selected(&look.id) && look.picture.is_some() {
            let _ = tx.send(Update::Selected(look.clone()));
        }
        look
    });
    let _ = tx.send(Update::Backgrounds(futures::future::join_all(items).await));
}

fn background_asset(item: &ProfileBackgroundItem) -> Asset<'_> {
    Asset {
        bucket: BACKGROUNDS,
        path: &item.storage_path,
        id: &item.id,
        version: item.asset_version,
    }
}

fn cached_catalog(db: &Database) -> Option<Vec<ProfileBackgroundItem>> {
    // Only a missing catalog signals the older on-disk format.
    match db.get_setting(CATALOG) {
        Ok(None) => None,
        Ok(Some(saved)) => Some(serde_json::from_str(&saved).unwrap_or_default()),
        Err(_) => Some(Vec::new()),
    }
}

fn cached_background(catalog: Option<&[ProfileBackgroundItem]>, dir: &Path, id: &str) -> Option<Look> {
    if id.is_empty() {
        return None;
    }
    let (name, file) = if let Some(items) = catalog {
        let item = items.iter().find(|item| item.id == id)?;
        (item.display_name.clone(), background_asset(item).file(dir))
    } else {
        // Older builds kept the PNGs but did not save the catalog.
        let prefix = format!("{}-v", safe_id(id));
        let file = std::fs::read_dir(dir.join(BACKGROUNDS))
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let version = name
                    .to_str()?
                    .strip_prefix(&prefix)?
                    .strip_suffix(".png")?
                    .parse::<i32>()
                    .ok()?;
                Some((version, entry.path()))
            })
            .max_by_key(|(version, _)| *version)?
            .1;
        (id.to_owned(), file)
    };
    available(&file).then(|| Look {
        id: id.to_owned(),
        name,
        color: None,
        picture: Some(Picture::File(file)),
    })
}

fn available(file: &Path) -> bool {
    file.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn safe_id(id: &str) -> String {
    let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    id.chars().map(|c| if known(c) { c } else { '_' }).collect()
}

struct Asset<'a> {
    bucket: &'a str,
    path: &'a str,
    id: &'a str,
    version: i32,
}
impl Asset<'_> {
    fn file(&self, folder: &Path) -> PathBuf {
        folder
            .join(self.bucket)
            .join(format!("{}-v{}.png", safe_id(self.id), self.version))
    }

    async fn fetch(&self, accounts: &Accounts, folder: &Path) -> Option<Picture> {
        let file = self.file(folder);
        if available(&file) {
            return Some(Picture::File(file));
        }
        let bytes = accounts
            .download_member_asset(self.bucket, self.path)
            .await
            .ok()?;
        let part = file.with_extension("part");
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(&part, bytes).ok()?;
        std::fs::rename(&part, &file).ok()?;
        Some(Picture::File(file))
    }
}

fn folder() -> Result<PathBuf> {
    let cache = dirs::cache_dir().ok_or("Cannot locate the application cache.")?;
    Ok(super::app_dir(&cache, HostOs::current()).join("membership"))
}

/// Kovelyx: a background kept by the account server. It is the person's own picture, not a gift
/// for members.
pub(crate) fn own_background(profile: &NuvioProfile) -> bool {
    let url = profile.profile_background_url.as_deref();
    url.is_some_and(|url| url.contains(nuvio_core::private_media::PATH))
}

fn images(avatars: &[Look]) -> Result<ImageCache> {
    let cache = dirs::cache_dir().ok_or("Cannot locate the application cache.")?;
    let folder = super::app_dir(&cache, HostOs::current()).join("images/profiles");
    // The account's own server may be on this network, and its avatars with it.
    let own = avatars.iter().find_map(|avatar| match &avatar.picture {
        Some(Picture::Link(link)) => Some(link.clone()),
        _ => None,
    });
    let guard = LocalTargetGuard::with_source(Arc::new(move || {
        own.clone()
            .into_iter()
            .chain(nuvio_core::private_media::server())
            .collect()
    }));
    let client = HttpClient::new(NetConfig::default()).map_err(err)?;
    let cache = ImageCache::new(client, folder, PICTURES).map_err(err)?;
    cache.with_local_target_guard(guard).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    use nuvio_sync::membership::MemberTier;

    #[test]
    fn cached_file_is_visible_before_verification_and_expiry_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let profile = NuvioProfile {
            profile_background_id: Some("sea".into()),
            ..Default::default()
        };
        let files = dir.path().join(BACKGROUNDS);
        std::fs::create_dir(&files).unwrap();
        let file = files.join("sea-v12.png");
        std::fs::write(&file, b"image").unwrap();
        std::fs::write(files.join("sea-v2.png"), b"old").unwrap();
        std::fs::write(files.join("sea-v13.part"), b"pending").unwrap();
        let forest = files.join("forest-v1.png");
        std::fs::write(&forest, b"second").unwrap();
        let second = NuvioProfile {
            profile_background_id: Some("forest".into()),
            ..Default::default()
        };
        let profiles = [profile.clone(), second.clone(), profile.clone()];
        let cached = || Looks::cached_in(&db, &profiles, Some(dir.path()));
        assert_eq!(cached().background(&profile), None);
        let access = MemberAccess {
            tier: Some(MemberTier::Supporter),
            entitlements: vec![CosmeticEntitlement::ProfileBackgrounds],
        };
        assert!(membership::remember(&db, &access));
        let mut looks = cached();
        assert!(looks.editable_backgrounds().is_none());
        assert_eq!(looks.background(&second), Some(Picture::File(forest)));
        assert_eq!(looks.backgrounds.as_ref().unwrap().len(), 2);
        let picture = Some(Picture::File(file));
        assert_eq!(looks.background(&profile), picture);
        looks.apply(Update::Public(vec![], None));
        assert_eq!(looks.background(&profile), picture);
        looks.apply(Update::Access(access));
        assert!(looks.editable_backgrounds().is_some());
        let mut missing = look("sea");
        missing.picture = None;
        looks.apply(Update::Backgrounds(vec![missing]));
        assert_eq!(looks.background(&profile), picture);
        assert!(membership::remember(&db, &MemberAccess::none()));
        looks.apply(Update::Access(membership::known(&db)));
        looks.apply(Update::Selected(look("sea")));
        assert_eq!(looks.background(&profile), None);
        assert_eq!(looks.tier, None);
        assert_eq!(cached().background(&profile), None);
    }

    #[test]
    fn catalog_controls_which_saved_version_can_be_shown() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let files = dir.path().join(BACKGROUNDS);
        std::fs::create_dir(&files).unwrap();
        std::fs::write(files.join("sea-v1.png"), b"old").unwrap();
        let item = ProfileBackgroundItem {
            id: "sea".into(),
            display_name: "Sea".into(),
            storage_path: "sea.png".into(),
            portrait_storage_path: None,
            asset_version: 2,
        };
        db.set_setting(CATALOG, &serde_json::to_string(&[item]).unwrap())
            .unwrap();
        let cached = || cached_background(cached_catalog(&db).as_deref(), dir.path(), "sea");
        assert!(cached().is_none());
        let file = files.join("sea-v2.png");
        std::fs::write(&file, b"").unwrap();
        assert!(cached().is_none());
        std::fs::write(&file, b"image").unwrap();
        assert_eq!(cached().unwrap().picture, Some(Picture::File(file)));
        db.set_setting(CATALOG, "[]").unwrap();
        assert!(cached().is_none());
    }

    fn look(id: &str) -> Look {
        Look {
            id: id.into(),
            name: id.into(),
            color: None,
            picture: Some(Picture::File(id.into())),
        }
    }

    #[test]
    fn a_profile_shows_its_own_picture_before_the_catalogs() {
        let looks = Looks {
            avatars: vec![look("one")],
            ..Looks::default()
        };
        let mut profile = NuvioProfile {
            avatar_id: Some("one".into()),
            ..NuvioProfile::default()
        };
        assert_eq!(looks.picture(&profile), look("one").picture);
        profile.avatar_url = Some("not a link".into());
        assert_eq!(looks.picture(&profile), look("one").picture);
        profile.avatar_url = Some("https://a.invalid/me.png".into());
        let own = Picture::Link("https://a.invalid/me.png".into());
        assert_eq!(looks.picture(&profile), Some(own));
        profile = NuvioProfile::default();
        profile.avatar_id = Some("gone".into());
        assert_eq!(looks.picture(&profile), None);
    }

    #[test]
    fn a_background_needs_the_membership() {
        let mut looks = Looks::default();
        let mut profile = NuvioProfile {
            profile_background_id: Some("sea".into()),
            ..NuvioProfile::default()
        };
        assert_eq!(looks.background(&profile), None);
        looks.backgrounds = Some(vec![look("sea")]);
        assert_eq!(looks.background(&profile), look("sea").picture);
        profile.profile_background_url = Some(" https://a.invalid/b.png ".into());
        let own = Picture::Link("https://a.invalid/b.png".into());
        assert_eq!(looks.background(&profile), Some(own));
    }
}
