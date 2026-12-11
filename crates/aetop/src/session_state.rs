// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What each coding session is doing right now, as its hooks last reported it.

use crate::util::store::{params, Connection};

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
