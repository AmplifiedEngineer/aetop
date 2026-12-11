// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Codex's plan windows, from the `rate_limits` its rollouts carry on every
//! `token_count` event.

use super::source::is_rollout;
use crate::harness::claude_code::source::{collect_jsonl, parse_iso8601_utc, read_lines};
use crate::limits::source::LimitsSource;
use crate::limits::store::{LimitRow, Source, Window};
use crate::util::time::Clock;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The `window_minutes` Codex reports for its short window.
const FIVE_HOUR_MINUTES: i64 = 300;
/// The `window_minutes` Codex reports for its weekly window.
const SEVEN_DAY_MINUTES: i64 = 10_080;
const WINDOW_KEYS: [&str; 2] = ["primary", "secondary"];

/// Reads the newest `token_count` event under the Codex sessions folder.
pub struct RolloutLimits {
    root: PathBuf,
}

impl RolloutLimits {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

impl LimitsSource for RolloutLimits {
    fn read(&self, _clock: &dyn Clock) -> Vec<LimitRow> {
        let mut files = Vec::new();
        collect_jsonl(&self.root, &mut files);
        files.retain(|file| is_rollout(file));
        // A rollout's name starts with the time its session began.
        files.sort_unstable_by(|a, b| b.cmp(a));
        files
            .iter()
            .find_map(|file| newest_token_count(file))
            .map(|event| rows_of(&event))
            .unwrap_or_default()
    }
}

/// The last `token_count` of a rollout: its time and its `rate_limits`.
struct TokenCount {
    at: Option<i64>,
    rate_limits: Option<Value>,
}

fn newest_token_count(file: &Path) -> Option<TokenCount> {
    let mut newest = None;
    read_lines(file, &mut |line| {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let payload = value.get("payload");
        let is_count = value.get("type").and_then(Value::as_str) == Some("event_msg")
            && payload.and_then(|p| p.get("type")).and_then(Value::as_str) == Some("token_count");
        if is_count {
            newest = Some(TokenCount {
                at: value
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601_utc),
                rate_limits: payload.and_then(|p| p.get("rate_limits")).cloned(),
            });
        }
    });
    newest
}

fn rows_of(event: &TokenCount) -> Vec<LimitRow> {
    let (Some(read_at), Some(limits)) = (event.at, event.rate_limits.as_ref()) else {
        return Vec::new();
    };
    WINDOW_KEYS
        .iter()
        .filter_map(|key| limits.get(key))
        .filter_map(|window| row_of(window, read_at))
        .collect()
}

fn row_of(window: &Value, read_at: i64) -> Option<LimitRow> {
    let kind = match window.get("window_minutes")?.as_i64()? {
        FIVE_HOUR_MINUTES => Window::FiveHour,
        SEVEN_DAY_MINUTES => Window::SevenDay,
        _ => return None,
    };
    let used_percent = window
        .get("used_percent")?
        .as_f64()
        .filter(|used| used.is_finite() && *used >= 0.0)?;
    Some(LimitRow {
        harness: super::ID.to_string(),
        window: kind,
        source: Source::Rollout,
        used_percent,
        resets_at: window.get("resets_at")?.as_i64()?,
        read_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::store::{Source, Window};
    use crate::util::time::fixed;

    const NEWEST_EVENT_AT: i64 = 1_796_895_000;
    const TOKEN_COUNT_AT: &str = "2026-12-10T09:30:00.000Z";

    fn fixture_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/limits/codex")
    }

    fn rows_of(root: PathBuf) -> Vec<LimitRow> {
        RolloutLimits::new(root).read(fixed(0).as_ref())
    }

    fn rollout_with(tag: &str, lines: &[String]) -> PathBuf {
        let root = crate::util::scratch_dir(tag);
        let dir = root.join("2026/12/10");
        std::fs::create_dir_all(&dir).unwrap();
        let name = "rollout-2026-12-10T09-00-00-0199bbbb-0000-7000-8000-000000000002.jsonl";
        std::fs::write(dir.join(name), lines.join("\n") + "\n").unwrap();
        root
    }

    fn token_count(rate_limits: &str) -> String {
        format!(
            r#"{{"timestamp":"{TOKEN_COUNT_AT}","type":"event_msg","payload":{{"type":"token_count","info":null{rate_limits}}}}}"#
        )
    }

    fn window(minutes: i64) -> String {
        format!(r#"{{"used_percent":20.0,"window_minutes":{minutes},"resets_at":1796900000}}"#)
    }

    #[test]
    fn the_newest_token_count_of_a_rollout_gives_the_five_hour_and_weekly_windows() {
        // Arrange
        let root = fixture_root();

        // Act
        let rows = rows_of(root);

        // Assert
        let row = |window, used, resets_at| LimitRow {
            harness: "codex".to_string(),
            window,
            source: Source::Rollout,
            used_percent: used,
            resets_at,
            read_at: NEWEST_EVENT_AT,
        };
        assert_eq!(
            rows,
            vec![
                row(Window::FiveHour, 18.5, 1_796_900_000),
                row(Window::SevenDay, 4.0, 1_797_400_000),
            ]
        );
    }

    #[test]
    fn a_rollout_without_a_usable_reading_gives_no_row() {
        // Arrange
        let both_unknown = format!(
            r#","rate_limits":{{"primary":{},"secondary":{}}}"#,
            window(60),
            window(1440)
        );
        let cases: [(&str, Vec<String>); 4] = [
            ("rate_limits missing", vec![token_count("")]),
            (
                "no token_count event",
                vec![r#"{"timestamp":"2026-12-10T09:00:00.000Z","type":"session_meta","payload":{"id":"x"}}"#.to_string()],
            ),
            ("malformed JSON line", vec!["{not json".to_string()]),
            ("unknown window_minutes", vec![token_count(&both_unknown)]),
        ];

        for (name, lines) in cases {
            // Act
            let rows = rows_of(rollout_with("codex-limits-none", &lines));

            // Assert
            assert!(rows.is_empty(), "{name} gave {rows:?}");
        }
    }

    #[test]
    fn a_window_of_an_unknown_length_is_skipped_and_the_other_is_kept() {
        // Arrange
        let limits = format!(
            r#","rate_limits":{{"primary":{},"secondary":{}}}"#,
            window(60),
            window(10_080)
        );
        let root = rollout_with("codex-limits-one-unknown", &[token_count(&limits)]);

        // Act
        let rows = rows_of(root);

        // Assert
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].window, Window::SevenDay);
    }

    #[test]
    fn a_missing_sessions_folder_gives_no_row() {
        // Arrange
        let root = crate::util::scratch_dir("codex-limits-missing");

        // Act
        let rows = rows_of(root);

        // Assert
        assert!(rows.is_empty());
    }

    #[test]
    fn the_newest_rollout_file_is_read_and_one_with_no_token_count_is_passed_over() {
        // Arrange
        let root = crate::util::scratch_dir("codex-limits-files");
        let dir = root.join("2026/12/10");
        std::fs::create_dir_all(&dir).unwrap();
        let limits = |minutes| {
            token_count(&format!(
                r#","rate_limits":{{"primary":{}}}"#,
                window(minutes)
            ))
        };
        let files = [
            (
                "rollout-2026-12-10T08-00-00-0199bbbb-0000-7000-8000-000000000003.jsonl",
                limits(300),
            ),
            (
                "rollout-2026-12-10T10-00-00-0199bbbb-0000-7000-8000-000000000004.jsonl",
                limits(10_080),
            ),
            (
                "rollout-2026-12-10T11-00-00-0199bbbb-0000-7000-8000-000000000005.jsonl",
                String::new(),
            ),
        ];
        for (name, line) in files {
            std::fs::write(dir.join(name), line + "\n").unwrap();
        }

        // Act
        let rows = rows_of(root);

        // Assert
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].window, Window::SevenDay);
    }
}
