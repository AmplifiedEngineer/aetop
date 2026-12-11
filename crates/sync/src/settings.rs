// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The sync settings. The caller keeps them, so this crate does not know where
//! they live. They never hold the token: they name the environment variable
//! that does.

use crate::token::DEFAULT_TOKEN_ENV;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The remote database URL. Sync runs only while it is set.
    pub remote: Option<String>,
    /// Local account keys that may sync. Empty means nothing syncs.
    pub accounts: Vec<String>,
    pub token_env: String,
    /// Set when the account list changed: the next push re-sends every row.
    pub reset_watermark: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            remote: None,
            accounts: Vec::new(),
            token_env: DEFAULT_TOKEN_ENV.to_string(),
            reset_watermark: false,
        }
    }
}

/// Where the caller keeps the settings. A store that cannot read its settings
/// says so, and is never overwritten by a save.
pub trait SettingsStore {
    /// A store with nothing in it means everything is off.
    fn load(&self) -> Result<Settings, String>;
    /// Writes every field. Clearing `remote` turns sync off.
    fn save(&self, settings: &Settings) -> Result<(), String>;
}
