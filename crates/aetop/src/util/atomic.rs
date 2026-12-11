// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! File writes that keep account and repo names owner-only.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static BEFORE_RENAME: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the next atomic write on this thread run `hook` after the temp file
/// is complete and before the rename, so a test can read in that gap.
#[cfg(test)]
pub(crate) fn pause_before_rename(hook: impl FnOnce() + 'static) {
    BEFORE_RENAME.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn run_before_rename_hook() {
    if let Some(hook) = BEFORE_RENAME.with(|h| h.borrow_mut().take()) {
        hook();
    }
}

/// Owner-only access for a directory: read, write and search.
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

/// Creates `dir` (and any missing parents) and makes the leaf owner-only on
/// unix, for state that holds account or repo names.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(PRIVATE_DIR_MODE))?;
    }
    Ok(())
}

/// Replaces the contents of `path` through a temp file in the same
/// directory and a rename, so a reader never sees a partial file. A new
/// file is owner-only on unix, and the content is flushed before the
/// rename. The caller creates the directory.
pub fn write_atomic_private(path: &Path, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_through_tmp(path, content.as_ref(), true)
}

/// Like [`write_atomic_private`] without the flush to disk, for a file a
/// hot path rewrites and that can be lost with the machine.
pub fn write_atomic_private_unsynced(
    path: &Path,
    content: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    write_through_tmp(path, content.as_ref(), false)
}

fn write_through_tmp(path: &Path, content: &[u8], sync: bool) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    let result = stage(&tmp, content, sync)
        .and_then(|()| match fs::metadata(path) {
            Ok(meta) => fs::set_permissions(&tmp, meta.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| {
            #[cfg(test)]
            run_before_rename_hook();
            fs::rename(&tmp, path)
        });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn stage(tmp: &Path, content: &[u8], sync: bool) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(tmp)?;
    file.write_all(content)?;
    if sync {
        file.sync_all()?;
    }
    Ok(())
}

/// Creates the database file owner-only before SQLite can make it with the
/// default umask (the WAL and shm files copy this mode), and tightens an
/// older, wider file.
pub fn make_db_file_private(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let error = |e: std::io::Error| format!("failed to secure {}: {e}", path.display());
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(error)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(error)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_private_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        // Arrange
        let root = crate::util::scratch_dir("atomic-private-dir");
        let dir = root.join("usage");

        // Act
        ensure_private_dir(&dir).unwrap();

        // Assert
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, PRIVATE_DIR_MODE);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_private_write_replaces_the_file_and_is_owner_only() {
        let dir = crate::util::scratch_dir("atomic-private");
        ensure_private_dir(&dir).unwrap();
        let file = dir.join("a.json");
        write_atomic_private(&file, "one").unwrap();
        write_atomic_private(&file, "two").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn a_db_file_is_created_and_tightened() {
        let dir = crate::util::scratch_dir("atomic-db");
        ensure_private_dir(&dir).unwrap();
        let file = dir.join("x.db");
        fs::write(&file, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        make_db_file_private(&file).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
