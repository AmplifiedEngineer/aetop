// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Where the tool keeps its own files.

use std::path::{Path, PathBuf};

/// A path below the home folder with `/` between its parts, so a `~/` label
/// reads the same on every system.
pub fn slash_path(below: &Path) -> String {
    below
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// The user's home directory, empty when it cannot be found.
pub fn home_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(home) = TEST_HOME.with(|h| h.borrow().clone()) {
        return home;
    }
    std::env::home_dir().unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Points [`home_dir`] at `home` for the current thread, so a test never
/// reads the developer's real files.
#[cfg(test)]
pub(crate) fn set_test_home(home: &Path) {
    TEST_HOME.with(|h| *h.borrow_mut() = Some(home.to_path_buf()));
}

/// `<home>/.ae/aetop`, the root for every file the tool owns. Takes
/// `home` explicitly so tests resolve it without the real `$HOME`.
pub fn root_from(home: &Path) -> PathBuf {
    home.join(".ae").join("aetop")
}

/// `<home>/.config/ae/shared`, where tools of the same family leave files for
/// each other.
pub fn shared_dir(home: &Path) -> PathBuf {
    home.join(".config").join("ae").join("shared")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_sits_under_the_ae_config_folder() {
        // Arrange
        let home = Path::new("/home/a");

        // Act
        let root = root_from(home);

        // Assert
        assert_eq!(root, Path::new("/home/a/.ae/aetop"));
    }
}
