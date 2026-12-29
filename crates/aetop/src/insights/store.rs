// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The kept insights. They quote the prompts, so they are in `history.db` with
//! the conversations: the sync never reads it, and `history.days` prunes it.

use super::{Insights, EVERY, MIN_MESSAGES, RECENT};
use crate::history;
use crate::machine_rows::LOCAL_MACHINE_SQL;
use crate::run::Paths;
use crate::util::store::{Connection, OpenFlags};
use std::time::Duration;

/// How long a read waits on a writer before it gives up.
pub(super) const READ_WAIT: Duration = Duration::from_millis(300);

/// The insights of session `id`, `None` when there are none.
pub fn read(paths: &Paths, id: &str) -> Option<Insights> {
    let db = history::path(paths);
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    conn.busy_timeout(READ_WAIT).ok()?;
    let (at, by, tips): (i64, String, String) = conn
        .query_row(
            "SELECT at, author, tips FROM insights WHERE session_id = ?1 AND at IS NOT NULL",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    let tips = serde_json::from_str(&tips).ok()?;
    Some(Insights { at, by, tips })
}

/// The sessions of this machine that are due, with their newest message.
pub(super) fn due(paths: &Paths, now: i64) -> Result<Vec<(String, i64)>, String> {
    let err = |e: crate::util::store::Error| e.to_string();
    let conn = crate::db::open_read_only(&paths.db, READ_WAIT)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT session_id, MAX(timestamp) FROM usage_events
             WHERE session_id IN (
                 SELECT session_id FROM usage_events
                 WHERE timestamp > ?1 AND machine = {LOCAL_MACHINE_SQL})
             GROUP BY session_id HAVING COUNT(*) >= ?2 ORDER BY 2 DESC"
        ))
        .map_err(err)?;
    let active: Vec<(String, i64)> = stmt
        .query_map([now - RECENT, MIN_MESSAGES], |r| Ok((r.get(0)?, r.get(1)?)))
        .and_then(|rows| rows.collect())
        .map_err(err)?;
    if active.is_empty() {
        return Ok(active);
    }
    let kept = history::open(&history::path(paths))?;
    let mut wait = kept
        .prepare(
            "SELECT COUNT(*) FROM insights
             WHERE session_id = ?1 AND (tried_at > ?2 OR last_message >= ?3)",
        )
        .map_err(err)?;
    let mut due = Vec::new();
    for (id, last) in active {
        let waits: i64 = wait
            .query_row((&id, now - EVERY, last), |r| r.get(0))
            .map_err(err)?;
        if waits == 0 {
            due.push((id, last));
        }
    }
    Ok(due)
}

/// Notes a run for session `id` up to its message at `last`, before it starts,
/// so one that fails is not started again at once.
pub(super) fn tried(paths: &Paths, id: &str, last: i64, now: i64) -> Result<(), String> {
    history::open(&history::path(paths))?
        .execute(
            "INSERT INTO insights (session_id, tried_at, last_message) VALUES (?1, ?2, ?3)
             ON CONFLICT (session_id) DO UPDATE SET tried_at = ?2, last_message = ?3",
            (id, now, last),
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(super) fn save(paths: &Paths, id: &str, new: &Insights) -> Result<(), String> {
    let tips = serde_json::to_string(&new.tips).map_err(|e| e.to_string())?;
    history::open(&history::path(paths))?
        .execute(
            "UPDATE insights SET at = ?2, author = ?3, tips = ?4 WHERE session_id = ?1",
            (id, new.at, &new.by, tips),
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}
