//! Saved settings of the open profile, read and written by their key. The Settings pages show them
//! from here, and a change is stored under the same keys the release uses.
use super::{Data, Result};
use std::{collections::HashMap, str::FromStr};

/// A key and its new value; without one the setting goes back to never having been set.
pub(crate) type Write = (&'static str, Option<String>);

#[derive(Clone, Debug, Default)]
pub(crate) struct Values {
    pub(crate) profile: i32,
    saved: HashMap<&'static str, Option<String>>,
}
impl Values {
    /// Whether these were read, and not those of another page.
    pub(crate) fn has(&self, keys: &[&'static str]) -> bool {
        keys.iter().all(|key| self.saved.contains_key(key))
    }
    /// What is stored, as it is.
    pub(crate) fn raw(&self, key: &str) -> Option<String> {
        debug_assert!(self.saved.contains_key(key), "{key} was not read");
        self.saved.get(key).cloned().flatten()
    }
    pub(crate) fn text(&self, key: &str) -> String {
        self.raw(key).unwrap_or_default()
    }
    pub(crate) fn flag(&self, key: &str, unset: bool) -> bool {
        self.parsed(key).unwrap_or(unset)
    }
    pub(crate) fn parsed<T: FromStr>(&self, key: &str) -> Option<T> {
        self.raw(key)?.trim().parse().ok()
    }
    /// The change, before it is stored.
    pub(crate) fn apply(&mut self, writes: &[Write]) {
        for (key, value) in writes {
            self.saved.insert(key, value.clone());
        }
    }
}

impl Data {
    pub(crate) fn setting_values(&self, keys: &[&'static str]) -> Result<Values> {
        let read = |key: &&'static str| Ok((*key, self.preference(key)?));
        Ok(Values {
            profile: self.profile,
            saved: keys.iter().map(read).collect::<Result<_>>()?,
        })
    }
    pub(crate) fn write_settings(&self, writes: &[Write]) -> Result<()> {
        writes
            .iter()
            .try_for_each(|(key, value)| self.put_preference(key, value.as_deref()))
    }

    #[cfg(test)]
    pub(crate) fn set(&self, key: &'static str, value: impl ToString) {
        self.write_settings(&[(key, Some(value.to_string()))]).unwrap();
    }
}
