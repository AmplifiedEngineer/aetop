// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The versioned shared rate limits file a Claude Code statusline keeps.

use crate::harness::claude_code::ID;
use crate::limits::source::LimitsSource;
use crate::limits::store::{LimitRow, Source, Window};
use crate::limits_source::{Snapshot, Window as Reading};
use crate::util::time::Clock;
use serde_json::Value;
use std::path::PathBuf;

/// The shared file's name; the digit is the contract version it holds.
pub const SHARED_FILE: &str = "claude-code-rate-limits.v1.json";
const SHARED_VERSION: i64 = 1;
const HARNESS_KEY: &str = "harness";
const RATE_LIMITS_KEY: &str = "rate_limits";
const WINDOW_KEYS: [&str; 2] = ["five_hour", "seven_day"];

pub struct RateLimitsFile {
    /// `~/.config/ae/shared`, where a statusline writer drops the shared file.
    shared_dir: PathBuf,
}

impl RateLimitsFile {
    pub fn new(shared_dir: PathBuf) -> Self {
        Self { shared_dir }
    }
}

impl LimitsSource for RateLimitsFile {
    fn read(&self, _clock: &dyn Clock) -> Vec<LimitRow> {
        match std::fs::read_to_string(self.shared_dir.join(SHARED_FILE)) {
            Ok(text) => shared_rows(&text),
            Err(_) => Vec::new(),
        }
    }
}

/// The rows of the shared file's text. A reading takes its time from the
/// file's `written_at`, so an old file never looks fresh.
fn shared_rows(text: &str) -> Vec<LimitRow> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let version = root.get("version").and_then(Value::as_i64);
    let Some(written_at) = root.get("written_at").and_then(Value::as_i64) else {
        return Vec::new();
    };
    let harness = root.get(HARNESS_KEY).and_then(Value::as_str);
    if version != Some(SHARED_VERSION) || harness != Some(ID) {
        return Vec::new();
    }
    // The contract keeps the windows at the top level; the statusline parser
    // expects them under `rate_limits`, as Claude Code passes them on stdin.
    let windows: serde_json::Map<String, Value> = WINDOW_KEYS
        .iter()
        .filter_map(|key| Some((key.to_string(), root.get(*key)?.clone())))
        .collect();
    let wrapped = serde_json::json!({ RATE_LIMITS_KEY: windows }).to_string();
    let Some(snapshot) = Snapshot::from_statusline(&wrapped, written_at) else {
        return Vec::new();
    };
    [
        (Window::FiveHour, snapshot.five_hour),
        (Window::SevenDay, snapshot.seven_day),
    ]
    .into_iter()
    .filter_map(|(window, reading)| Some(row(window, Source::File, &reading?, written_at)))
    .collect()
}

fn row(window: Window, source: Source, reading: &Reading, read_at: i64) -> LimitRow {
    LimitRow {
        harness: ID.to_string(),
        window,
        source,
        used_percent: reading.used_percentage,
        resets_at: reading.resets_at,
        read_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::store::{fresh_rows, insert, SCHEMA_SQL};
    use crate::util::store::Connection;
    use crate::util::time::FakeClock;

    const NOW: i64 = 1_797_001_200;
    const MINUTE: i64 = 60;
    const V1_FIXTURE: &str =
        include_str!("../../../../tests/fixtures/limits/claude-code-rate-limits.v1.json");

    struct Homes {
        shared: PathBuf,
    }

    impl Homes {
        fn new(tag: &str) -> Self {
            let root = crate::util::scratch_dir(tag);
            let homes = Self {
                shared: root.join("shared"),
            };
            std::fs::create_dir_all(&homes.shared).unwrap();
            homes
        }

        fn write_shared(&self, text: &str) {
            std::fs::write(self.shared.join(SHARED_FILE), text).unwrap();
        }

        fn read(&self) -> Vec<LimitRow> {
            RateLimitsFile::new(self.shared.clone()).read(FakeClock::at(NOW).as_ref())
        }
    }

    fn row(window: Window, source: Source, used: f64, resets_at: i64, read_at: i64) -> LimitRow {
        LimitRow {
            harness: "claude-code".to_string(),
            window,
            source,
            used_percent: used,
            resets_at,
            read_at,
        }
    }

    #[test]
    fn the_shared_file_fixture_gives_both_windows_read_when_it_was_written() {
        // Arrange
        let homes = Homes::new("file-v1");
        homes.write_shared(V1_FIXTURE);

        // Act
        let rows = homes.read();

        // Assert
        assert_eq!(
            rows,
            vec![
                row(Window::FiveHour, Source::File, 23.5, 1_797_013_800, NOW),
                row(Window::SevenDay, Source::File, 41.0, 1_797_253_200, NOW),
            ]
        );
    }

    #[test]
    fn a_shared_file_of_another_version_is_rejected() {
        // Arrange
        let homes = Homes::new("file-v2");
        homes.write_shared(&V1_FIXTURE.replace("\"version\":1", "\"version\":2"));

        // Act
        let rows = homes.read();

        // Assert
        assert!(rows.is_empty());
    }

    #[test]
    fn a_shared_file_that_cannot_be_trusted_gives_no_row() {
        // Arrange
        let cases = [
            ("not json", "{broken".to_string()),
            (
                "no written_at",
                V1_FIXTURE.replace("\"written_at\":1797001200,", ""),
            ),
            (
                "no windows",
                r#"{"version":1,"harness":"claude-code","written_at":1797001200}"#.to_string(),
            ),
            (
                "another harness",
                V1_FIXTURE.replace("\"harness\":\"claude-code\"", "\"harness\":\"codex\""),
            ),
            (
                "no harness",
                V1_FIXTURE.replace("\"harness\":\"claude-code\",", ""),
            ),
        ];

        for (name, text) in cases {
            let homes = Homes::new("file-bad");
            homes.write_shared(&text);

            // Act
            let rows = homes.read();

            // Assert
            assert!(rows.is_empty(), "{name}");
        }
    }

    #[test]
    fn no_file_at_all_gives_no_row() {
        // Arrange
        let homes = Homes::new("file-none");

        // Act
        let rows = homes.read();

        // Assert
        assert!(rows.is_empty());
    }

    #[test]
    fn a_file_written_twenty_minutes_ago_is_read_but_the_dashboard_treats_it_as_stale() {
        // Arrange
        let homes = Homes::new("file-stale");
        homes.write_shared(&V1_FIXTURE.replace("1797001200", &(NOW - 20 * MINUTE).to_string()));
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();

        // Act
        let rows = homes.read();
        for stored in &rows {
            insert(&conn, stored).unwrap();
        }
        let shown = fresh_rows(&conn, "claude-code", NOW).unwrap();

        // Assert
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.read_at == NOW - 20 * MINUTE));
        assert!(shown.is_empty());
    }
}
