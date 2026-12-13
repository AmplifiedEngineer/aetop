// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What each coding session is doing right now, as its hooks last reported it.

use crate::aggregate::SECONDS_PER_DAY;
use crate::util::store::{params, Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

/// How long a hook waits for the database write lock. A hook must not stall a
/// session, so a busy database loses the update instead.
const HOOK_BUSY_TIMEOUT: Duration = Duration::from_millis(300);

pub const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS session_state (
    session_id TEXT PRIMARY KEY,
    harness TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('working', 'waiting', 'stopped')),
    updated_at INTEGER NOT NULL
);";

/// How many days a session's last state is kept.
pub const SESSION_STATE_KEEP_DAYS: i64 = 7;

/// The state a hook event leaves a session in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Working,
    Waiting,
    Stopped,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Working => "working",
            Status::Waiting => "waiting",
            Status::Stopped => "stopped",
        }
    }
}

/// Records `status` as the newest state of the session, replacing its row.
pub fn upsert(
    conn: &Connection,
    session_id: &str,
    harness: &str,
    status: Status,
    updated_at: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO session_state (session_id, harness, state, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(session_id) DO UPDATE SET
             harness = excluded.harness,
             state = excluded.state,
             updated_at = excluded.updated_at",
        params![session_id, harness, status.as_str(), updated_at],
    )
    .map(drop)
    .map_err(|e| format!("cannot record the state of session {session_id}: {e}"))
}

/// Deletes the states last updated before the keep time, as of `now`, and
/// returns how many went.
pub fn prune(conn: &Connection, now: i64) -> Result<usize, String> {
    let oldest = now.saturating_sub(SESSION_STATE_KEEP_DAYS * SECONDS_PER_DAY);
    conn.execute(
        "DELETE FROM session_state WHERE updated_at < ?1",
        params![oldest],
    )
    .map_err(|e| format!("cannot prune the session states: {e}"))
}

/// Records the state through a small open meant for a hook: only a database
/// that exists, a short wait for the write lock, and no schema work. Any
/// failure is an error the caller may drop.
pub fn record(
    db: &Path,
    session_id: &str,
    harness: &str,
    status: Status,
    updated_at: i64,
) -> Result<(), String> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| format!("cannot open the usage database at {}: {e}", db.display()))?;
    conn.busy_timeout(HOOK_BUSY_TIMEOUT)
        .map_err(|e| format!("cannot set the busy timeout: {e}"))?;
    upsert(&conn, session_id, harness, status, updated_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn remaining(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT session_id FROM session_state ORDER BY session_id")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn prune_drops_a_state_older_than_the_keep_time_and_keeps_the_rest() {
        // Arrange
        let path = crate::util::scratch_dir("session-state-prune").join("usage.db");
        let conn = crate::db::open_db(&path).unwrap();
        let keep = SESSION_STATE_KEEP_DAYS * SECONDS_PER_DAY;
        upsert(
            &conn,
            "too-old",
            "claude-code",
            Status::Stopped,
            NOW - keep - 1,
        )
        .unwrap();
        upsert(
            &conn,
            "on-the-edge",
            "claude-code",
            Status::Stopped,
            NOW - keep,
        )
        .unwrap();
        upsert(
            &conn,
            "recent",
            "claude-code",
            Status::Working,
            NOW - SECONDS_PER_DAY,
        )
        .unwrap();

        // Act
        let removed = prune(&conn, NOW).unwrap();

        // Assert
        assert_eq!(removed, 1);
        assert_eq!(remaining(&conn), vec!["on-the-edge", "recent"]);
    }
}
