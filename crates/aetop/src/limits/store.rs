// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `limits` table: the plan windows each source last read, and the read
//! the dashboard makes of it.

use super::{LimitPeriod, SECONDS_PER_MINUTE};
use crate::aggregate::SECONDS_PER_DAY;
use crate::util::store::{params, Connection};

/// A reading older than this is not shown. Three poll intervals, so one missed
/// poll never blanks the dashboard.
pub const LIMITS_FRESH_MINUTES: i64 = 15;
const LIMITS_FRESH_SECONDS: i64 = LIMITS_FRESH_MINUTES * SECONDS_PER_MINUTE;

/// Readings are kept this long, for the history a later view can draw.
const LIMITS_KEEP_DAYS: i64 = 7;

/// The retention in seconds, which bounds how far back stored readings reach.
pub const LIMITS_KEEP_SECONDS: i64 = LIMITS_KEEP_DAYS * SECONDS_PER_DAY;

pub const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS limits (
    harness TEXT NOT NULL,
    window TEXT NOT NULL,
    source TEXT NOT NULL,
    used_percent REAL NOT NULL,
    resets_at INTEGER NOT NULL,
    read_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_limits_read ON limits (harness, window, read_at);";

/// The plan window a reading is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Window {
    FiveHour,
    SevenDay,
}

impl Window {
    fn as_str(self) -> &'static str {
        match self {
            Window::FiveHour => "five_hour",
            Window::SevenDay => "seven_day",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Window::FiveHour, Window::SevenDay]
            .into_iter()
            .find(|w| w.as_str() == text)
    }

    pub fn period(self) -> LimitPeriod {
        match self {
            Window::FiveHour => LimitPeriod::FiveHour,
            Window::SevenDay => LimitPeriod::SevenDay,
        }
    }
}

/// Where a reading came from. The dashboard names it beside the number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Claude Code's `/usage` command, run by the collector.
    Probe,
    /// The shared rate limits file the statusline keeps.
    File,
    /// The `rate_limits` of a Codex rollout.
    Rollout,
    /// Anthropic's usage endpoint, called with the Claude Code login token.
    Token,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Probe => "probe",
            Source::File => "file",
            Source::Rollout => "rollout",
            Source::Token => "token",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Source::Probe, Source::File, Source::Rollout, Source::Token]
            .into_iter()
            .find(|s| s.as_str() == text)
    }

    /// The name the dashboard shows.
    pub fn label(self) -> &'static str {
        match self {
            Source::Probe => "usage probe",
            Source::File => "rate limits file",
            Source::Rollout => "Codex rollout",
            Source::Token => "login token",
        }
    }
}

/// One stored reading of a window.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitRow {
    pub harness: String,
    pub window: Window,
    pub source: Source,
    pub used_percent: f64,
    pub resets_at: i64,
    pub read_at: i64,
}

pub fn insert(conn: &Connection, row: &LimitRow) -> Result<(), String> {
    conn.execute(
        "INSERT INTO limits (harness, window, source, used_percent, resets_at, read_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6
         WHERE NOT EXISTS (
             SELECT 1 FROM limits
             WHERE harness = ?1 AND window = ?2 AND source = ?3 AND read_at = ?6
         )",
        params![
            row.harness,
            row.window.as_str(),
            row.source.as_str(),
            row.used_percent,
            row.resets_at,
            row.read_at
        ],
    )
    .map(drop)
    .map_err(|e| format!("cannot store a {} limit reading: {e}", row.harness))
}

/// Whether a reading taken at `read_at` still counts as current at `now`.
pub fn is_fresh(read_at: i64, now: i64) -> bool {
    (now.saturating_sub(LIMITS_FRESH_SECONDS)..=now).contains(&read_at)
}

/// Deletes the readings older than the keep time, as of `now`.
pub fn prune(conn: &Connection, now: i64) -> Result<(), String> {
    let oldest = now.saturating_sub(LIMITS_KEEP_SECONDS);
    conn.execute("DELETE FROM limits WHERE read_at < ?1", params![oldest])
        .map(drop)
        .map_err(|e| format!("cannot prune the limit readings: {e}"))
}

/// The newest reading of each window of `harness` that is at most
/// [`LIMITS_FRESH_MINUTES`] old at `now`.
pub fn fresh_rows(conn: &Connection, harness: &str, now: i64) -> Result<Vec<LimitRow>, String> {
    let failed = |e| format!("cannot read the {harness} limit readings: {e}");
    let mut statement = conn
        .prepare(
            "SELECT window, source, used_percent, resets_at, read_at FROM limits
             WHERE harness = ?1 AND read_at BETWEEN ?2 AND ?3
             ORDER BY read_at DESC, rowid DESC",
        )
        .map_err(failed)?;
    let found = statement
        .query_map(
            params![harness, now.saturating_sub(LIMITS_FRESH_SECONDS), now],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .map_err(failed)?;
    let mut newest: Vec<LimitRow> = Vec::new();
    for found in found {
        let (window, source, used_percent, resets_at, read_at) = found.map_err(failed)?;
        // A row this build cannot name is left out rather than guessed.
        let (Some(window), Some(source)) = (Window::parse(&window), Source::parse(&source)) else {
            continue;
        };
        if newest.iter().all(|row| row.window != window) {
            newest.push(LimitRow {
                harness: harness.to_string(),
                window,
                source,
                used_percent,
                resets_at,
                read_at,
            });
        }
    }
    newest.sort_by_key(|row| row.window);
    Ok(newest)
}

/// One stored reading for a burn-up. `resets_at` names the window it belongs
/// to, so a reading of a window that has ended can be told apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryReading {
    pub period: LimitPeriod,
    pub read_at: i64,
    pub used_percent: f64,
    pub resets_at: i64,
}

/// Every stored reading of the five hour and weekly windows of `harness` read
/// at or after `since`, oldest first.
pub fn history_rows(
    conn: &Connection,
    harness: &str,
    since: i64,
) -> Result<Vec<HistoryReading>, String> {
    let failed = |e| format!("cannot read the {harness} limit history: {e}");
    let mut statement = conn
        .prepare(
            "SELECT window, read_at, used_percent, resets_at FROM limits
             WHERE harness = ?1 AND read_at >= ?2
             ORDER BY read_at, rowid",
        )
        .map_err(failed)?;
    let found = statement
        .query_map(params![harness, since], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(failed)?;
    let mut history = Vec::new();
    for found in found {
        let (window, read_at, used_percent, resets_at) = found.map_err(failed)?;
        // A row this build cannot name is left out rather than guessed.
        if let Some(window) = Window::parse(&window) {
            history.push(HistoryReading {
                period: window.period(),
                read_at,
                used_percent,
                resets_at,
            });
        }
    }
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::time::{Clock, FakeClock};

    const NOW: i64 = 1_800_000_000;
    const HARNESS: &str = "claude-code";

    fn table() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        conn
    }

    fn hist(period: LimitPeriod, read_at: i64, used_percent: f64) -> HistoryReading {
        HistoryReading {
            period,
            read_at,
            used_percent,
            resets_at: NOW + 3_600,
        }
    }

    fn reading(window: Window, source: Source, used: f64, read_at: i64) -> LimitRow {
        LimitRow {
            harness: HARNESS.to_string(),
            window,
            source,
            used_percent: used,
            resets_at: NOW + 3_600,
            read_at,
        }
    }

    #[test]
    fn a_row_one_minute_old_is_shown_with_its_source() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);
        let row = reading(Window::FiveHour, Source::Probe, 42.0, NOW - 60);
        insert(&conn, &row).unwrap();

        // Act
        let shown = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap();

        // Assert
        assert_eq!(shown, vec![row]);
        assert_eq!(shown[0].source.label(), "usage probe");
    }

    #[test]
    fn a_row_exactly_fifteen_minutes_old_is_fresh() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);
        let row = reading(Window::SevenDay, Source::File, 9.0, NOW - 15 * 60);
        insert(&conn, &row).unwrap();

        // Act
        let shown = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap();

        // Assert
        assert_eq!(shown, vec![row]);
    }

    #[test]
    fn a_row_fifteen_minutes_and_a_second_old_is_not_shown() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);
        insert(
            &conn,
            &reading(Window::FiveHour, Source::Probe, 42.0, NOW - 15 * 60 - 1),
        )
        .unwrap();

        // Act
        let shown = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap();

        // Assert
        assert!(shown.is_empty());
    }

    #[test]
    fn a_row_ageing_past_the_limit_on_the_clock_drops_out() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);
        insert(
            &conn,
            &reading(Window::FiveHour, Source::Probe, 42.0, NOW - 14 * 60),
        )
        .unwrap();
        let before = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap().len();

        // Act
        clock.advance(2 * 60);
        let after = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap().len();

        // Assert
        assert_eq!((before, after), (1, 0));
    }

    #[test]
    fn no_row_is_the_empty_state() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);

        // Act
        let shown = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap();

        // Assert
        assert!(shown.is_empty());
    }

    #[test]
    fn two_fresh_rows_for_one_window_show_the_newer() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);
        let older = reading(Window::FiveHour, Source::File, 30.0, NOW - 600);
        let newer = reading(Window::FiveHour, Source::Probe, 35.0, NOW - 60);
        insert(&conn, &newer).unwrap();
        insert(&conn, &older).unwrap();

        // Act
        let shown = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap();

        // Assert
        assert_eq!(shown, vec![newer]);
    }

    #[test]
    fn each_window_shows_its_own_newest_row_and_other_harnesses_are_left_out() {
        // Arrange
        let conn = table();
        let clock = FakeClock::at(NOW);
        let five = reading(Window::FiveHour, Source::Probe, 30.0, NOW - 60);
        let seven = reading(Window::SevenDay, Source::File, 12.0, NOW - 120);
        let mut other = reading(Window::FiveHour, Source::Rollout, 99.0, NOW - 10);
        other.harness = "codex".to_string();
        for row in [&five, &seven, &other] {
            insert(&conn, row).unwrap();
        }

        // Act
        let shown = fresh_rows(&conn, HARNESS, clock.now_secs()).unwrap();

        // Assert
        assert_eq!(shown, vec![five, seven]);
    }

    #[test]
    fn pruning_drops_readings_older_than_a_week_and_keeps_the_rest() {
        // Arrange
        let conn = table();
        let week = 7 * 24 * 3_600;
        for read_at in [NOW - week - 1, NOW - week, NOW] {
            insert(
                &conn,
                &reading(Window::FiveHour, Source::Probe, 1.0, read_at),
            )
            .unwrap();
        }

        // Act
        prune(&conn, NOW).unwrap();

        // Assert
        let kept: Vec<i64> = conn
            .prepare("SELECT read_at FROM limits ORDER BY read_at")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(kept, [NOW - week, NOW]);
    }

    #[test]
    fn inserting_the_same_reading_twice_stores_one_row() {
        // Arrange
        let conn = table();
        let row = reading(Window::FiveHour, Source::Rollout, 7.0, NOW - 60);

        // Act
        insert(&conn, &row).unwrap();
        insert(&conn, &row).unwrap();

        // Assert
        let stored: i64 = conn
            .query_row("SELECT COUNT(*) FROM limits", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, 1);
    }

    #[test]
    fn a_reading_from_the_future_is_not_fresh() {
        // Arrange
        let conn = table();
        insert(
            &conn,
            &reading(Window::FiveHour, Source::File, 1.0, NOW + 1),
        )
        .unwrap();

        // Act
        let shown = fresh_rows(&conn, HARNESS, NOW).unwrap();

        // Assert
        assert!(shown.is_empty());
        assert!(!is_fresh(NOW + 1, NOW));
        assert!(is_fresh(NOW - 15 * 60, NOW));
    }

    #[test]
    fn history_lists_the_stored_windows_of_one_harness_oldest_first() {
        // Arrange
        let conn = table();
        let week = 7 * 24 * 3_600;
        let mut codex = reading(Window::SevenDay, Source::Rollout, 99.0, NOW - 50);
        codex.harness = "codex".to_string();
        for row in [
            reading(Window::SevenDay, Source::Token, 30.0, NOW - 10),
            reading(Window::SevenDay, Source::Token, 10.0, NOW - 3_000),
            reading(Window::FiveHour, Source::Probe, 5.0, NOW - 2_000),
            reading(Window::SevenDay, Source::Token, 20.0, NOW - 1_000),
            codex,
        ] {
            insert(&conn, &row).unwrap();
        }

        // Act
        let history = history_rows(&conn, HARNESS, NOW - week).unwrap();

        // Assert
        assert_eq!(
            history,
            vec![
                hist(LimitPeriod::SevenDay, NOW - 3_000, 10.0),
                hist(LimitPeriod::FiveHour, NOW - 2_000, 5.0),
                hist(LimitPeriod::SevenDay, NOW - 1_000, 20.0),
                hist(LimitPeriod::SevenDay, NOW - 10, 30.0),
            ]
        );
    }

    #[test]
    fn history_of_an_empty_table_is_empty() {
        // Arrange
        let conn = table();

        // Act
        let history = history_rows(&conn, HARNESS, 0).unwrap();

        // Assert
        assert!(history.is_empty());
    }

    #[test]
    fn history_leaves_out_a_reading_older_than_since() {
        // Arrange
        let conn = table();
        let since = NOW - 7 * 24 * 3_600;
        for read_at in [since - 1, since] {
            insert(
                &conn,
                &reading(Window::SevenDay, Source::Token, 8.0, read_at),
            )
            .unwrap();
        }

        // Act
        let history = history_rows(&conn, HARNESS, since).unwrap();

        // Assert
        assert_eq!(history, vec![hist(LimitPeriod::SevenDay, since, 8.0)]);
    }
}
