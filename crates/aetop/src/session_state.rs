// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What each coding session is doing right now, as its hooks last reported it.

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
