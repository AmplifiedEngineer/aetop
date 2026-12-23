// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Reads the text `claude -p "/usage" --output-format json` prints. The text
//! is not a documented format, so a line that does not match is dropped and
//! the other line still counts. Nothing is ever guessed.

use crate::limits::store::Window;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use serde_json::Value;

/// One window as the text states it.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindow {
    pub window: Window,
    pub used_percent: f64,
    pub resets_at: i64,
}

/// A reset further ahead than this is not believed: the longest window is a
/// week.
const MAX_RESET_AHEAD_DAYS: i64 = 8;
const SECONDS_PER_DAY: i64 = 86_400;
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const SESSION_LABEL: &str = "current session";
const WEEK_LABEL: &str = "current week (all models)";

/// The windows stated in `stdout`, the JSON the probe printed. `now` places a
/// reset time that names no year.
pub fn parse(stdout: &str, now: i64) -> Vec<UsageWindow> {
    let Ok(reply) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    if reply.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Vec::new();
    }
    let Some(text) = reply.get("result").and_then(Value::as_str) else {
        return Vec::new();
    };
    let mut windows: Vec<UsageWindow> = Vec::new();
    for found in text.lines().filter_map(|line| parse_line(line, now)) {
        if windows.iter().all(|w| w.window != found.window) {
            windows.push(found);
        }
    }
    windows
}

fn parse_line(line: &str, now: i64) -> Option<UsageWindow> {
    let (label, rest) = line.split_once(':')?;
    let window = match label.trim().to_ascii_lowercase().as_str() {
        SESSION_LABEL => Window::FiveHour,
        WEEK_LABEL => Window::SevenDay,
        _ => return None,
    };
    let (used, reset) = rest.split_once("used")?;
    let used_percent = used
        .trim()
        .strip_suffix('%')?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|used| used.is_finite() && *used >= 0.0)?;
    let at = reset.to_ascii_lowercase().find("resets")? + "resets".len();
    Some(UsageWindow {
        window,
        used_percent,
        resets_at: parse_reset(&reset[at..], now)?,
    })
}

/// `3:30pm (Zone)` or `Dec 14, 10am (Zone)`: the next such moment at or after
/// `now` in the named zone.
fn parse_reset(text: &str, now: i64) -> Option<i64> {
    let (when, zone) = text.split_once('(')?;
    let zone = TimeZone::get(zone.split_once(')')?.0.trim()).ok()?;
    let words: Vec<String> = when
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty() && !word.eq_ignore_ascii_case("at"))
        .map(str::to_ascii_lowercase)
        .collect();
    let (time, dates) = match words.as_slice() {
        [time] => (time, dates_from_today(now, &zone)?),
        [month, day, time] => (time, dates_in_year_or_next(month, day, now, &zone)?),
        _ => return None,
    };
    let (hour, minute) = parse_time(time)?;
    let latest = now.saturating_add(MAX_RESET_AHEAD_DAYS * SECONDS_PER_DAY);
    dates
        .into_iter()
        .filter_map(|date| {
            let moment = date
                .at(hour, minute, 0, 0)
                .to_zoned_datetime(zone.clone())
                .ok()?;
            Some(moment.timestamp().as_second())
        })
        .find(|at| *at >= now)
        .filter(|at| *at <= latest)
}

/// Today in `zone` and the day after.
fn dates_from_today(now: i64, zone: &TimeZone) -> Option<Vec<Date>> {
    let today = Timestamp::from_second(now)
        .ok()?
        .to_zoned_datetime(zone.clone())
        .date();
    Some(vec![today, today.tomorrow().ok()?])
}

/// That month and day this year in `zone`, then next year.
fn dates_in_year_or_next(month: &str, day: &str, now: i64, zone: &TimeZone) -> Option<Vec<Date>> {
    let month = MONTHS
        .iter()
        .position(|name| month.starts_with(name))
        .and_then(|index| i8::try_from(index + 1).ok())?;
    let day: i8 = day
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .parse()
        .ok()?;
    let year = Timestamp::from_second(now)
        .ok()?
        .to_zoned_datetime(zone.clone())
        .year();
    Some(
        [year, year.checked_add(1)?]
            .into_iter()
            .filter_map(|year| Date::new(year, month, day).ok())
            .collect(),
    )
}

/// `3pm`, `3:30pm`, `12am` or `15:30`, as hour and minute.
fn parse_time(word: &str) -> Option<(i8, i8)> {
    let (clock, meridiem) = match word.strip_suffix("am") {
        Some(clock) => (clock, Some(false)),
        None => match word.strip_suffix("pm") {
            Some(clock) => (clock, Some(true)),
            None => (word, None),
        },
    };
    let (hour, minute) = match clock.split_once(':') {
        Some((hour, minute)) => (hour.parse::<i8>().ok()?, minute.parse::<i8>().ok()?),
        None => (clock.parse::<i8>().ok()?, 0),
    };
    let hour = match meridiem {
        Some(pm) if (1..=12).contains(&hour) => hour % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None => hour,
    };
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some((hour, minute))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-11 12:00 in Sao Paulo, which has no daylight saving time.
    const NOW: i64 = 1_797_001_200;
    const HOUR: i64 = 3_600;
    const RECORDED: &str = include_str!("../../../../tests/fixtures/limits/claude-code-usage.json");

    fn reply(text: &str) -> String {
        serde_json::json!({"type": "result", "is_error": false, "result": text}).to_string()
    }

    fn window(window: Window, used_percent: f64, resets_at: i64) -> UsageWindow {
        UsageWindow {
            window,
            used_percent,
            resets_at,
        }
    }

    #[test]
    fn the_recorded_reply_gives_the_session_and_all_model_week_windows() {
        // Arrange
        let session_resets = NOW + 3 * HOUR + HOUR / 2;
        let week_resets = NOW + 70 * HOUR;

        // Act
        let windows = parse(RECORDED, NOW);

        // Assert
        assert_eq!(
            windows,
            vec![
                window(Window::FiveHour, 42.0, session_resets),
                window(Window::SevenDay, 17.0, week_resets),
            ]
        );
    }

    #[test]
    fn the_current_wording_with_at_and_a_long_zone_is_read() {
        // Arrange
        let text = reply(
            "Current session: 86% used \u{b7} resets Dec 23 at 12:40am (Australia/Sydney)\n\nCurrent week (all models): 8% used \u{b7} resets Dec 28 at 2pm (Australia/Sydney)",
        );

        // Act
        let windows = parse(&text, 1_797_932_000);

        // Assert
        assert_eq!(windows.len(), 2);
    }

    #[test]
    fn a_reset_with_no_date_that_has_passed_today_means_tomorrow() {
        // Arrange
        let text = reply("Current session: 10% used · resets 9am (America/Sao_Paulo)");

        // Act
        let windows = parse(&text, NOW);

        // Assert
        assert_eq!(
            windows,
            vec![window(Window::FiveHour, 10.0, NOW + 21 * HOUR)]
        );
    }

    #[test]
    fn a_date_in_january_read_in_december_means_next_year() {
        // Arrange
        let december_30 = 1_798_642_800;
        let january_2_noon_utc = 1_798_891_200;
        let text =
            reply("Current week (all models): 3.5% used · resets Jan 2, 9am (America/Sao_Paulo)");

        // Act
        let windows = parse(&text, december_30);

        // Assert
        assert_eq!(
            windows,
            vec![window(Window::SevenDay, 3.5, january_2_noon_utc)]
        );
    }

    #[test]
    fn a_24_hour_time_and_a_dash_for_the_dot_are_still_read() {
        // Arrange
        let text = reply("Current session: 7% used - resets 15:30 (America/Sao_Paulo)");

        // Act
        let windows = parse(&text, NOW);

        // Assert
        assert_eq!(
            windows,
            vec![window(Window::FiveHour, 7.0, NOW + 3 * HOUR + HOUR / 2)]
        );
    }

    #[test]
    fn a_line_that_cannot_be_read_is_dropped_and_the_other_still_counts() {
        // Arrange
        let cases = [
            ("no time zone", "Current session: 42% used · resets 3:30pm"),
            (
                "unknown time zone",
                "Current session: 42% used · resets 3:30pm (Mars/Base)",
            ),
            (
                "no percent",
                "Current session: lots used · resets 3:30pm (UTC)",
            ),
            ("no reset", "Current session: 42% used"),
            (
                "a reset far ahead",
                "Current session: 42% used · resets Aug 1, 3pm (UTC)",
            ),
            (
                "a time that is not a time",
                "Current session: 42% used · resets soon (UTC)",
            ),
        ];

        for (name, line) in cases {
            let text = reply(&format!(
                "{line}\nCurrent week (all models): 17% used · resets Dec 14, 10am (America/Sao_Paulo)"
            ));

            // Act
            let windows = parse(&text, NOW);

            // Assert
            assert_eq!(
                windows,
                vec![window(Window::SevenDay, 17.0, NOW + 70 * HOUR)],
                "{name}"
            );
        }
    }

    #[test]
    fn a_reply_that_is_not_a_result_gives_nothing() {
        // Arrange
        let error = serde_json::json!({"is_error": true, "result": "Current session: 1% used · resets 3pm (UTC)"}).to_string();
        let replies = ["not json", "{}", r#"{"result": 5}"#, error.as_str(), ""];

        for stdout in replies {
            // Act
            let windows = parse(stdout, NOW);

            // Assert
            assert!(windows.is_empty(), "{stdout}");
        }
    }
}
