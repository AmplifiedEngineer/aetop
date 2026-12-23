// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Which credential each session used, for the sessions that have it stored.
//! The `session_account_spans` table holds the spans. Ingest labels each event
//! with the account of the latest span that began at or before the event.
//!
//! A login token is never stored, logged or printed. Only its fingerprint is:
//! the first 8 hex digits of a SHA-256 over a fixed prefix and the token, with
//! the prefix `token:`. It cannot be turned back into the token.

use crate::account_store::err;
use crate::util::store::Connection;
use sha2::{Digest, Sha256};

pub const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS session_account_spans (
    session_id TEXT NOT NULL,
    since INTEGER NOT NULL,
    account TEXT NOT NULL,
    PRIMARY KEY (session_id, since)
);";

/// The variable that holds a long lived login token.
pub const TOKEN_ENV: &str = "CLAUDE_CODE_OAUTH_TOKEN";

const DOMAIN: &str = "amplifiedengineer-account-v1:";

/// `token:` and 8 hex digits that identify `token` without revealing it.
pub fn fingerprint(token: &str) -> String {
    let digest = Sha256::digest(format!("{DOMAIN}{token}").as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("token:{hex}")
}

/// The fingerprint of the token in this environment, if one is set.
pub fn env_fingerprint() -> Option<String> {
    std::env::var(TOKEN_ENV)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .map(|t| fingerprint(&t))
}

/// The spans of one session, oldest first.
pub struct Spans(Vec<(i64, String)>);

impl Spans {
    /// The account of the latest span that began at or before `ts`, else of
    /// the earliest span, else none.
    pub fn account_at(&self, ts: i64) -> Option<&str> {
        let started = self.0.partition_point(|(since, _)| *since <= ts);
        self.0
            .get(started.saturating_sub(1))
            .map(|(_, account)| account.as_str())
    }
}

/// The spans recorded for `session_id`.
pub fn spans_of(conn: &Connection, session_id: &str) -> Result<Spans, String> {
    let read = |e| err("read a session account", e);
    let mut stmt = conn
        .prepare(
            "SELECT since, account FROM session_account_spans
             WHERE session_id = ?1 ORDER BY since",
        )
        .map_err(read)?;
    let rows = stmt
        .query_map([session_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(read)?;
    Ok(Spans(rows.collect::<Result<_, _>>().map_err(read)?))
}

/// The account of `session_id` at time `ts`, if its credential was recorded.
pub fn of_session_at(
    conn: &Connection,
    session_id: &str,
    ts: i64,
) -> Result<Option<String>, String> {
    Ok(spans_of(conn, session_id)?
        .account_at(ts)
        .map(str::to_string))
}

/// Stores a span the way an earlier write left it.
#[cfg(test)]
pub fn add_span(conn: &Connection, session: &str, account: &str, since: i64) {
    conn.execute(
        "INSERT INTO session_account_spans (session_id, since, account) VALUES (?1, ?2, ?3)",
        (session, since, account),
    )
    .expect("store a span");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_db;
    use crate::util::scratch_dir;

    #[test]
    fn a_fingerprint_is_stable_short_and_differs_per_token() {
        let a = fingerprint("one");
        assert_eq!(a, fingerprint("one"));
        assert_ne!(a, fingerprint("two"));
        assert!(
            a.starts_with("token:") && a.len() == "token:".len() + 8,
            "{a}"
        );
        // A fixed vector: a change here would split every stored account.
        assert_eq!(fingerprint("abc"), "token:29350e97");
    }

    #[test]
    fn a_time_takes_the_latest_span_before_it_else_the_earliest() {
        // Arrange
        let conn = open_db(&scratch_dir("session-account-spans").join("u.db")).unwrap();
        add_span(&conn, "s1", "token:aaaa1111", 500);
        add_span(&conn, "s1", "token:bbbb2222", 900);
        let at = |ts| of_session_at(&conn, "s1", ts).unwrap();

        // Act and assert
        assert_eq!(at(100).as_deref(), Some("token:aaaa1111"));
        assert_eq!(at(899).as_deref(), Some("token:aaaa1111"));
        assert_eq!(at(900).as_deref(), Some("token:bbbb2222"));
        assert_eq!(of_session_at(&conn, "other", 900).unwrap(), None);
    }
}
