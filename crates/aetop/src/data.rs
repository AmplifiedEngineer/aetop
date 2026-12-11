// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Where data lives: the databases and the other files the tool owns sit in
//! one folder, `~/.config/ae/aetop`, next to its settings. This is the only
//! place that names the folder.

use std::path::{Path, PathBuf};

/// The data folder for the user at `home`. It is created (owner-only) when a
/// database is opened in it.
pub fn data_dir(home: &Path) -> PathBuf {
    crate::config::root(home)
}

/// The file name of the usage database inside the data folder.
pub const USAGE_DB_FILE: &str = "usage.db";

/// The usage database for the user at `home`.
pub fn usage_db(home: &Path) -> PathBuf {
    data_dir(home).join(USAGE_DB_FILE)
}

/// The folder for files that can be fetched again, next to the data folder.
pub fn cache_dir(home: &Path) -> PathBuf {
    crate::config::root(home).join("cache")
}

/// The refreshed copy of the price list inside the cache folder.
pub const PRICE_CACHE_FILE: &str = "litellm-prices.json";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_lives_in_the_aetop_folder() {
        // Arrange
        let home = Path::new("/h");

        // Act
        let (data, db, cache) = (data_dir(home), usage_db(home), cache_dir(home));

        // Assert
        assert_eq!(data, Path::new("/h/.config/ae/aetop"));
        assert_eq!(db, Path::new("/h/.config/ae/aetop/usage.db"));
        assert_eq!(cache, Path::new("/h/.config/ae/aetop/cache"));
    }
}
