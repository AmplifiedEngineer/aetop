// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! When Claude Code counts as in use, which is when the limits poller runs and
//! the collector stays up.

use super::{SECONDS_PER_HOUR, SECONDS_PER_MINUTE};
use crate::harness::claude_code;
use crate::session_state::Status;
use crate::util::store::{params, Connection};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

/// A heartbeat or telemetry batch this recent means Claude Code is in use.
pub const ACTIVITY_WINDOW_MINUTES: i64 = 10;
/// A session that is not stopped counts as open for this long after its last
/// hook. Hooks fire only at start, stop and notification, so a long turn sends
/// nothing in between.
pub const OPEN_SESSION_MAX_HOURS: i64 = 6;

/// What, besides a client, keeps the collector from idling out.
#[derive(Clone)]
pub enum KeepAlive {
    /// A Claude Code session that the database says is open.
    OpenSession(Arc<Mutex<Connection>>),
    #[cfg(test)]
    Flag(Arc<std::sync::atomic::AtomicBool>),
}

impl KeepAlive {
    /// Whether it holds at `now`. A database that cannot be read does not.
    pub fn holds(&self, now: i64) -> bool {
        match self {
            Self::OpenSession(conn) => conn
                .lock()
                .map(|conn| open_session(&conn, now))
                .unwrap_or(false),
            #[cfg(test)]
            Self::Flag(open) => open.load(Ordering::SeqCst),
        }
    }
}

/// When the collector last heard from a client, in clock seconds. The receiver
/// sets it and the poller reads it.
#[derive(Clone, Default)]
pub struct Activity(Arc<AtomicI64>);

impl Activity {
    pub fn new(at: i64) -> Self {
        Self(Arc::new(AtomicI64::new(at)))
    }

    pub fn touch(&self, at: i64) {
        self.0.store(at, Ordering::SeqCst);
    }

    pub fn last(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Whether a Claude Code session is open at `now`. A database that cannot be
/// read counts as no session.
pub fn open_session(conn: &Connection, now: i64) -> bool {
    let oldest = now.saturating_sub(OPEN_SESSION_MAX_HOURS * SECONDS_PER_HOUR);
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_state
                       WHERE harness = ?1 AND state != ?2 AND updated_at >= ?3)",
        params![claude_code::ID, Status::Stopped.as_str(), oldest],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

/// Whether Claude Code is in use at `now`: a client was heard from lately, or
/// a session is open.
pub fn is_active(activity: &Activity, conn: &Connection, now: i64) -> bool {
    let window = ACTIVITY_WINDOW_MINUTES * SECONDS_PER_MINUTE;
    now.saturating_sub(activity.last()) <= window || open_session(conn, now)
}

/// Keeps the collector up while a Claude Code session is open, so a long turn
/// with telemetry off does not stop the poller.
pub fn keep_alive_while_open(conn: Connection) -> KeepAlive {
    KeepAlive::OpenSession(Arc::new(Mutex::new(conn)))
}
