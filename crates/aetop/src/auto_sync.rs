// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Sync without a command: the database token in a file only its owner reads,
//! since a background service has no shell variables, and the run the
//! collector makes every `sync.intervalMinutes`.

use crate::run::Paths;
use crate::util::atomic::write_atomic_private;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TOKEN_FILE: &str = "sync-token";
const SECS_PER_MINUTE: u64 = 60;

/// Where the saved token is.
pub fn token_path(paths: &Paths) -> PathBuf {
    paths.db.with_file_name(TOKEN_FILE)
}

/// The saved token, `None` without one.
pub fn saved_token(paths: &Paths) -> Option<String> {
    let text = std::fs::read_to_string(token_path(paths)).ok()?;
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

pub fn save_token(paths: &Paths, token: &str) -> Result<(), String> {
    let path = token_path(paths);
    write_atomic_private(&path, token.trim())
        .map_err(|e| format!("cannot save the token to {}: {e}", path.display()))
}

/// Deletes the saved token. True when there was one.
pub fn forget_token(paths: &Paths) -> Result<bool, String> {
    let path = token_path(paths);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("cannot delete {}: {e}", path.display())),
    }
}

/// Runs sync on a thread of its own, one at a time, for a loop that must not
/// wait on the network.
#[derive(Default)]
pub struct Keeper {
    running: Option<JoinHandle<()>>,
    last: Option<Instant>,
}

impl Keeper {
    /// Whether a run is due: sync is on, the interval is not 0 and it has
    /// passed since the last run.
    fn due(&self, paths: &Paths) -> bool {
        let minutes = crate::config::sync_interval_minutes(&paths.home);
        let every = Duration::from_secs(minutes.saturating_mul(SECS_PER_MINUTE));
        !every.is_zero()
            && self.last.is_none_or(|last| last.elapsed() >= every)
            && crate::sync_cmd::is_on(&paths.home)
    }

    pub fn tick(&mut self, paths: &Paths) {
        if self.running.as_ref().is_some_and(|r| !r.is_finished()) || !self.due(paths) {
            return;
        }
        self.last = Some(Instant::now());
        let paths = paths.clone();
        self.running = Some(std::thread::spawn(move || {
            // A failure is kept for `aetop sync status`, and the next run tries again.
            let _ = crate::sync_cmd::run_quietly(&paths);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(name: &str) -> Paths {
        Paths::from_home(&crate::util::scratch_dir(name))
    }

    #[test]
    fn a_token_is_saved_for_its_owner_only_and_can_be_forgotten() {
        let paths = paths("sync-token");
        std::fs::create_dir_all(token_path(&paths).parent().unwrap()).unwrap();

        save_token(&paths, " secret\n").unwrap();
        let saved = saved_token(&paths);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(token_path(&paths)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }

        assert_eq!(saved.as_deref(), Some("secret"));
        assert_eq!(forget_token(&paths), Ok(true));
        assert_eq!(
            (forget_token(&paths), saved_token(&paths)),
            (Ok(false), None)
        );
    }

    #[test]
    fn nothing_is_due_while_sync_is_off() {
        assert!(!Keeper::default().due(&paths("sync-off")));
    }
}
