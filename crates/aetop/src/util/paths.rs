// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Where the tool keeps its own files.

use std::path::{Path, PathBuf};

/// `<home>/.config/ae/aetop`, the root for every file the tool owns. Takes
/// `home` explicitly so tests resolve it without the real `$HOME`.
pub fn root_from(home: &Path) -> PathBuf {
    home.join(".config").join("ae").join("aetop")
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
        assert_eq!(root, Path::new("/home/a/.config/ae/aetop"));
    }
}
