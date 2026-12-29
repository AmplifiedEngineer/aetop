// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The sync settings. The caller keeps them, so this crate does not know where
//! they live. They never hold the token: they name the environment variable
//! that does.

use crate::token::DEFAULT_TOKEN_ENV;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The remote database URL. It stays after `disable`, so `purge` can still
    /// reach the remote.
    pub remote: Option<String>,
    /// Sync runs only while this is set and `remote` is too.
    pub enabled: bool,
    /// Local account keys that may sync. Empty means nothing syncs.
    pub accounts: Vec<String>,
    /// What the other machines call this one. None sends no name.
    pub name: Option<String>,
    pub token_env: String,
    /// Set when the account list changed: the next push re-sends every row.
    pub reset_watermark: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            remote: None,
            enabled: false,
            accounts: Vec::new(),
            name: None,
            token_env: DEFAULT_TOKEN_ENV.to_string(),
            reset_watermark: false,
        }
    }
}

impl Settings {
    /// The remote to sync with, or none while sync is off.
    #[must_use]
    pub fn active_remote(&self) -> Option<&str> {
        self.remote.as_deref().filter(|_| self.enabled)
    }
}

/// Where the caller keeps the settings. A store that cannot read its settings
/// says so, and is never overwritten by a save.
pub trait SettingsStore {
    /// A store with nothing in it means everything is off.
    fn load(&self) -> Result<Settings, String>;
    /// Writes every field.
    fn save(&self, settings: &Settings) -> Result<(), String>;
    /// Clears the pending watermark reset and writes nothing else, so a
    /// `disable` or `enable` that ran during the push stands. The reset stays
    /// when the account list no longer matches `pushed`, because the new list
    /// still needs a full push.
    fn clear_reset_watermark(&self, pushed: &Settings) -> Result<(), String>;
}
