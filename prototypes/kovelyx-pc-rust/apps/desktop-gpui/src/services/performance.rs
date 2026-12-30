//! Device-local, per-profile preferences. The image folder is shared by the account,
//! so the active profile chooses its limit.
use super::{Data, Database, Result, err};
use serde::{Deserialize, Serialize};

pub(crate) const MIB: u64 = 1024 * 1024;
pub(crate) const REFRESH: [(&str, i64); 12] = [
    ("Always refresh", 0),
    ("5 minutes", 5),
    ("15 minutes", 15),
    ("30 minutes", 30),
    ("1 hour", 60),
    ("3 hours", 180),
    ("6 hours", 360),
    ("12 hours", 720),
    ("1 day", 1440),
    ("3 days", 4320),
    ("7 days", 10080),
    ("Manual only", -1),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Performance {
    pub preload: bool,
    pub instant: bool,
    pub refresh: usize,
    pub disk_mib: u32,
    pub memory_mib: u32,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            preload: true,
            instant: false,
            refresh: 2,
            disk_mib: 1024,
            memory_mib: 160,
        }
    }
}

impl Performance {
    fn key(profile: i32) -> String {
        nuvio_storage::profile_setting_key("desktop_performance", profile)
    }
    pub(super) fn load(db: &Database, profile: i32) -> Result<Self> {
        let raw = db.get_setting(&Self::key(profile)).map_err(err)?;
        Ok(raw
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
            .bounded())
    }
    fn bounded(mut self) -> Self {
        self.disk_mib = self.disk_mib.clamp(256, 10240) / 256 * 256;
        self.memory_mib = self.memory_mib.clamp(64, 1024) / 32 * 32;
        if self.refresh >= REFRESH.len() {
            self.refresh = Self::default().refresh;
        }
        self
    }
    pub(crate) fn disk_bytes(self) -> u64 {
        u64::from(self.disk_mib) * MIB
    }
    pub(crate) fn due(self, age_ms: i64) -> bool {
        let minutes = REFRESH[self.refresh].1;
        !self.instant || age_ms < 0 || (minutes >= 0 && age_ms >= minutes * 60_000)
    }
}

impl Data {
    pub(crate) fn save_performance(&mut self, prefs: Performance) -> Result<()> {
        let prefs = prefs.bounded();
        self.db
            .set_setting(
                &Performance::key(self.profile),
                &serde_json::to_string(&prefs).map_err(err)?,
            )
            .map_err(err)?;
        self.performance = prefs;
        if let Some(cache) = &self.images {
            cache.set_budget(prefs.disk_bytes());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_and_freshness_are_local_to_the_profile() {
        let db = std::sync::Arc::new(Database::open_in_memory().unwrap());
        let mut data = Data::new(db.clone(), 1, 1).unwrap();
        let mut p = data.performance;
        assert!(p.preload && !p.instant && p.due(0));
        p.instant = true;
        p.disk_mib = u32::MAX;
        p.memory_mib = 0;
        data.save_performance(p).unwrap();
        p = Performance::load(&db, 1).unwrap();
        assert_eq!(p.disk_bytes(), 10 * 1024 * MIB);
        assert_eq!(p.memory_mib, 64);
        assert!(!p.due(899_999) && p.due(900_000) && p.due(-1));
        p.refresh = 0;
        assert!(p.due(0));
        p.refresh = REFRESH.len() - 1;
        assert!(!p.due(i64::MAX));
        assert_eq!(Performance::load(&db, 2).unwrap(), Performance::default());
    }
}
