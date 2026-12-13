// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The recent sessions for the Sessions panel, read from aetop's own store:
//! the usage rows say what a session cost and where it ran, and
//! `session_state` says what its hooks last reported.

use crate::session_view::{Record, State};
use crate::util::store::Connection;

/// How many sessions one read returns.
pub const RECENT_LIMIT: usize = 200;

/// The `limit` sessions with the newest activity, newest first. Repo, branch
/// and context size come from each session's newest usage row.
pub fn recent(conn: &Connection, limit: usize) -> Result<Vec<Record>, String> {
    let fail = |e: crate::util::store::Error| format!("cannot read the recent sessions: {e}");
    let mut stmt = conn
        .prepare(
            "WITH recent AS (
                 SELECT session_id, MAX(timestamp) AS last_at, SUM(cost_usd) AS cost
                 FROM usage_events GROUP BY session_id
                 ORDER BY last_at DESC, session_id LIMIT ?1)
             SELECT r.session_id, e.agent, e.repo, e.branch, r.last_at, r.cost,
                    e.input_tokens + e.cache_read_tokens + e.cache_creation_tokens,
                    s.state, s.updated_at
             FROM recent r
             JOIN usage_events e ON e.event_id = (
                 SELECT event_id FROM usage_events
                 WHERE session_id = r.session_id
                 ORDER BY timestamp DESC, event_id DESC LIMIT 1)
             LEFT JOIN session_state s ON s.session_id = r.session_id
             ORDER BY r.last_at DESC, r.session_id",
        )
        .map_err(fail)?;
    let rows = stmt
        .query_map([limit as i64], |r| {
            let stored: Option<String> = r.get(7)?;
            Ok(Record {
                id: r.get(0)?,
                agent: r.get(1)?,
                repo: r.get(2)?,
                branch: r.get(3)?,
                last_activity: r.get(4)?,
                cost_usd: r.get(5)?,
                context_tokens: r.get::<_, i64>(6)?.try_into().unwrap_or_default(),
                state: stored.as_deref().and_then(State::from_stored),
                state_at: r.get(8)?,
            })
        })
        .map_err(fail)?;
    rows.collect::<Result<_, _>>().map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{open_db, upsert_usage_event};
    use crate::session_state::{self, Status};
    use crate::session_view::State;
    use crate::UsageEvent;

    const NOW: i64 = 1_788_400_000;

    fn conn(tag: &str) -> crate::util::store::Connection {
        open_db(&crate::util::scratch_dir(tag).join("usage.db")).unwrap()
    }

    fn event(session: &str, ago: i64, repo: &str, branch: &str) -> UsageEvent {
        UsageEvent {
            event_id: format!("{session}-{ago}"),
            timestamp: NOW - ago,
            session_id: session.into(),
            agent: "claude-code".into(),
            model: "claude-sonnet-5".into(),
            repo: repo.into(),
            branch: branch.into(),
            input_tokens: 1_000,
            cache_creation_tokens: 200,
            cache_read_tokens: 30_000,
            cost_usd: 0.5,
            ..UsageEvent::default()
        }
    }

    #[test]
    fn sessions_come_newest_first_with_their_hook_state_repo_and_branch() {
        // Arrange
        let conn = conn("sessions-two");
        upsert_usage_event(&conn, &event("old", 600, "alpha", "main")).unwrap();
        upsert_usage_event(&conn, &event("new", 20, "beta", "feat/x")).unwrap();
        session_state::upsert(&conn, "new", "claude-code", Status::Working, NOW - 20).unwrap();
        session_state::upsert(&conn, "old", "claude-code", Status::Stopped, NOW - 600).unwrap();
        // Act
        let got = recent(&conn, 10).unwrap();
        // Assert
        let shown: Vec<_> = got
            .iter()
            .map(|r| (r.id.as_str(), r.state, r.repo.as_str(), r.branch.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("new", Some(State::Working), "beta", "feat/x"),
                ("old", Some(State::Stopped), "alpha", "main"),
            ]
        );
    }

    #[test]
    fn a_session_without_a_state_row_is_read_from_usage_alone() {
        // Arrange
        let conn = conn("sessions-no-state");
        upsert_usage_event(&conn, &event("s", 60, "alpha", "main")).unwrap();
        // Act
        let got = recent(&conn, 10).unwrap();
        // Assert
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].state, None);
        assert_eq!(got[0].last_activity, NOW - 60);
        assert_eq!(got[0].context_tokens, 31_200);
        assert_eq!(got[0].cost_usd, 0.5);
    }

    #[test]
    fn the_cost_adds_up_and_the_newest_request_sets_repo_and_context() {
        // Arrange
        let conn = conn("sessions-newest");
        upsert_usage_event(&conn, &event("s", 600, "alpha", "main")).unwrap();
        let mut newest = event("s", 5, "beta", "");
        newest.cache_read_tokens = 0;
        upsert_usage_event(&conn, &newest).unwrap();
        // Act
        let got = recent(&conn, 10).unwrap();
        // Assert
        assert_eq!((got[0].repo.as_str(), got[0].branch.as_str()), ("beta", ""));
        assert_eq!(got[0].context_tokens, 1_200);
        assert_eq!(got[0].cost_usd, 1.0);
    }

    #[test]
    fn the_limit_keeps_the_newest_sessions_and_an_empty_store_gives_none() {
        // Arrange
        let conn = conn("sessions-limit");
        assert!(recent(&conn, 10).unwrap().is_empty());
        for (i, id) in ["a", "b", "c"].into_iter().enumerate() {
            upsert_usage_event(&conn, &event(id, 100 - i as i64, "r", "b")).unwrap();
        }
        // Act
        let got = recent(&conn, 2).unwrap();
        // Assert
        let ids: Vec<_> = got.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["c", "b"]);
    }
}
