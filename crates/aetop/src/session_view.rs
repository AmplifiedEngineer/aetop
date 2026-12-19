// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The data the terminal view's sessions panel shows: a record per agent
//! session and the small formatters for it.

use crate::limits::activity::OPEN_SESSION_MAX_HOURS;

const DAY: i64 = 86_400;
const SECONDS_PER_HOUR: i64 = 3600;

/// What a session's hooks last reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Working,
    Waiting,
    Stopped,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Working => "working",
            State::Waiting => "waiting",
            State::Stopped => "stopped",
        }
    }

    /// The state as `session_state` stores it, `None` for a word it does not know.
    pub fn from_stored(text: &str) -> Option<State> {
        match text {
            "working" => Some(State::Working),
            "waiting" => Some(State::Waiting),
            "stopped" => Some(State::Stopped),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub agent: String,
    pub repo: String,
    pub branch: String,
    /// `None` when no hook has reported for the session.
    pub state: Option<State>,
    /// When the state was last reported, `None` without a state.
    pub state_at: Option<i64>,
    pub last_activity: i64,
    /// Prompt size of the newest request: input plus cache read plus cache write.
    pub context_tokens: u64,
    pub cost_usd: f64,
}

impl Record {
    /// The record as it reads at `now`: a working or waiting state that no hook
    /// has refreshed for the open-session limit is dropped, since the turn
    /// ended without a stop hook.
    pub fn aged(mut self, now: i64) -> Record {
        let open = matches!(self.state, Some(State::Working | State::Waiting));
        let quiet = self
            .state_at
            .is_some_and(|at| now - at > OPEN_SESSION_MAX_HOURS * SECONDS_PER_HOUR);
        if open && quiet {
            self.state = None;
        }
        self
    }
}

/// `3m`, `2h`, `4d` since `then`, or `now` under a minute.
pub fn age(then: i64, now: i64) -> String {
    let s = (now - then).max(0);
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / DAY),
    }
}

/// `182k` or `1.2M` tokens, `-` for none.
pub fn tokens(n: u64) -> String {
    match n {
        0 => "-".into(),
        1..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000;

    #[test]
    fn ages_and_token_counts_read_short() {
        assert_eq!(age(NOW - 5, NOW), "now");
        assert_eq!(age(NOW - 90, NOW), "1m");
        assert_eq!(age(NOW - 7300, NOW), "2h");
        assert_eq!(age(NOW - 3 * DAY, NOW), "3d");
        assert_eq!(tokens(0), "-");
        assert_eq!(tokens(182_000), "182k");
        assert_eq!(tokens(1_250_000), "1.2M");
    }

    #[test]
    fn every_state_has_its_label_and_reads_back_from_its_stored_word() {
        let labels = [
            (State::Working, "working"),
            (State::Waiting, "waiting"),
            (State::Stopped, "stopped"),
        ];
        for (state, want) in labels {
            assert_eq!(state.label(), want);
            assert_eq!(State::from_stored(want), Some(state));
        }
        assert_eq!(State::from_stored("crashed"), None);
    }

    const HOUR: i64 = 3600;

    fn record(state: Option<State>, state_at: Option<i64>) -> Record {
        Record {
            id: "s".into(),
            agent: "claude-code".into(),
            repo: "r".into(),
            branch: "b".into(),
            state,
            state_at,
            last_activity: NOW,
            context_tokens: 0,
            cost_usd: 0.0,
        }
    }

    #[test]
    fn a_working_or_waiting_state_older_than_six_hours_shows_no_state() {
        let cases = [
            (State::Working, 5 * HOUR + 59 * 60, Some(State::Working)),
            (State::Working, 6 * HOUR, Some(State::Working)),
            (State::Working, 6 * HOUR + 60, None),
            (State::Working, 7 * HOUR, None),
            (State::Waiting, 5 * HOUR + 59 * 60, Some(State::Waiting)),
            (State::Waiting, 7 * HOUR, None),
            (State::Stopped, 7 * HOUR, Some(State::Stopped)),
        ];
        for (state, ago, want) in cases {
            // Arrange
            let r = record(Some(state), Some(NOW - ago));
            // Act
            let got = r.aged(NOW).state;
            // Assert
            assert_eq!(got, want, "{state:?} {ago}s ago");
        }
    }

    #[test]
    fn a_record_without_a_state_stays_without_one() {
        // Arrange
        let r = record(None, None);
        // Act
        let got = r.aged(NOW).state;
        // Assert
        assert_eq!(got, None);
    }
}
