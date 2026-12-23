// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The collector's limits poller: while Claude Code is in use, every interval
//! it tries the harness's sources in order and stores the first fresh reading.

use super::activity::{is_active, Activity};
use super::source::LimitsSource;
use super::store::{insert, is_fresh, prune, LimitRow};
use crate::session_state;
use crate::util::store::Connection;
use crate::util::time::{Clock, SharedClock};
use std::time::Duration;

/// How often, in clock seconds, the collector steps the poller. A step reads
/// the database only to learn whether Claude Code is in use.
pub const LIMITS_TICK: Duration = Duration::from_secs(5);
/// How often the stepping loop reads the clock, since a clock a test moves by
/// hand cannot wake a sleeping thread.
pub const LIMITS_POLL: Duration = Duration::from_secs(1);

/// What one step of the poller did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// The last poll is still within the interval.
    NotDue,
    /// Nobody is using Claude Code, so nothing was read.
    Inactive,
    /// The sources were tried; `stored` says whether one gave a fresh reading.
    Polled { stored: bool },
}

pub struct Poller {
    sources: Vec<Box<dyn LimitsSource>>,
    interval_seconds: i64,
    clock: SharedClock,
    activity: Activity,
    conn: Connection,
    next_poll: Option<i64>,
}

impl Poller {
    pub fn new(
        sources: Vec<Box<dyn LimitsSource>>,
        interval_seconds: i64,
        clock: SharedClock,
        activity: Activity,
        conn: Connection,
    ) -> Self {
        Self {
            sources,
            interval_seconds,
            clock,
            activity,
            conn,
            next_poll: None,
        }
    }

    /// One step: polls when an interval has passed since the last poll and
    /// Claude Code is in use.
    pub fn tick(&mut self) -> Tick {
        let now = self.clock.now_secs();
        if self.next_poll.is_some_and(|at| now < at) {
            return Tick::NotDue;
        }
        if !is_active(&self.activity, &self.conn, now) {
            return Tick::Inactive;
        }
        // Set before the read, so a poll that finds nothing still waits out
        // the interval instead of running `claude` on every step.
        self.next_poll = Some(now.saturating_add(self.interval_seconds));
        Tick::Polled {
            stored: store_first_fresh(&self.conn, &self.sources, self.clock.as_ref()),
        }
    }
}

/// Stores the readings of the first source that has any fresh one, and says
/// whether there was one. A source that gives nothing, or only readings too
/// old to show, hands over to the next.
pub fn store_first_fresh(
    conn: &Connection,
    sources: &[Box<dyn LimitsSource>],
    clock: &dyn Clock,
) -> bool {
    for source in sources {
        let rows = source.read(clock);
        // Taken after the read: a probe takes seconds, so a reading stamped
        // when it finished is later than the time before it started.
        let now = clock.now_secs();
        let fresh: Vec<LimitRow> = rows
            .into_iter()
            .filter(|row| is_fresh(row.read_at, now))
            .collect();
        if fresh.is_empty() {
            continue;
        }
        for row in &fresh {
            if let Err(why) = insert(conn, row) {
                crate::say::notice(&why);
            }
        }
        let _ = prune(conn, now);
        let _ = session_state::prune(conn, now);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregate::SECONDS_PER_DAY;
    use crate::limits::activity::{ACTIVITY_WINDOW_MINUTES, OPEN_SESSION_MAX_HOURS};
    use crate::limits::store::{fresh_rows, LimitRow, Source, Window};
    use crate::session_state::{upsert, Status, SESSION_STATE_KEEP_DAYS};
    use crate::util::time::{Clock, FakeClock};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const NOW: i64 = 1_800_000_000;
    const MINUTE: i64 = 60;
    const HOUR: i64 = 3_600;
    const INTERVAL: i64 = 5 * MINUTE;
    const HARNESS: &str = "claude-code";

    /// A source that answers a fixed way and counts its calls.
    struct Fake {
        answer: Option<(Source, i64)>,
        calls: Arc<AtomicUsize>,
    }

    impl LimitsSource for Fake {
        fn read(&self, clock: &dyn Clock) -> Vec<LimitRow> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.answer
                .map(|(source, age)| LimitRow {
                    harness: HARNESS.to_string(),
                    window: Window::FiveHour,
                    source,
                    used_percent: 30.0,
                    resets_at: clock.now_secs() + HOUR,
                    read_at: clock.now_secs() - age,
                })
                .into_iter()
                .collect()
        }
    }

    struct Rig {
        poller: Poller,
        clock: Arc<FakeClock>,
        activity: Activity,
        reader: Connection,
        conn_for_state: Connection,
        calls: Vec<Arc<AtomicUsize>>,
    }

    fn rig(tag: &str, answers: &[Option<(Source, i64)>]) -> Rig {
        let path = crate::util::scratch_dir(tag).join("usage.db");
        let clock = FakeClock::at(NOW);
        let activity = Activity::new(NOW);
        let calls: Vec<_> = answers.iter().map(|_| Arc::default()).collect();
        let sources = answers
            .iter()
            .zip(&calls)
            .map(|(answer, calls)| -> Box<dyn LimitsSource> {
                Box::new(Fake {
                    answer: *answer,
                    calls: Arc::clone(calls),
                })
            })
            .collect();
        Rig {
            poller: Poller::new(
                sources,
                INTERVAL,
                clock.clone(),
                activity.clone(),
                crate::db::open_db(&path).unwrap(),
            ),
            clock,
            activity,
            reader: crate::db::open_db(&path).unwrap(),
            conn_for_state: crate::db::open_db(&path).unwrap(),
            calls,
        }
    }

    impl Rig {
        fn called(&self, source: usize) -> usize {
            self.calls[source].load(Ordering::SeqCst)
        }

        fn shown(&self) -> Vec<LimitRow> {
            fresh_rows(&self.reader, HARNESS, self.clock.now_secs()).unwrap()
        }

        fn heard_from_client(&self, seconds_ago: i64) {
            self.activity.touch(self.clock.now_secs() - seconds_ago);
        }

        fn session(&self, id: &str, harness: &str, status: Status, seconds_ago: i64) {
            let at = self.clock.now_secs() - seconds_ago;
            upsert(&self.conn_for_state, id, harness, status, at).unwrap();
        }
    }

    #[test]
    fn the_first_source_with_a_fresh_reading_wins_and_the_rest_are_not_asked() {
        // Arrange
        let mut rig = rig(
            "poller-first",
            &[Some((Source::Probe, 0)), Some((Source::File, 0))],
        );

        // Act
        let tick = rig.poller.tick();

        // Assert
        assert_eq!(tick, Tick::Polled { stored: true });
        assert_eq!(rig.shown()[0].source, Source::Probe);
        assert_eq!((rig.called(0), rig.called(1)), (1, 0));
    }

    /// A source whose read takes `seconds` and stamps the reading at its end.
    struct Slow {
        clock: Arc<FakeClock>,
        seconds: i64,
    }

    impl LimitsSource for Slow {
        fn read(&self, _: &dyn Clock) -> Vec<LimitRow> {
            self.clock.advance(self.seconds);
            vec![LimitRow {
                harness: HARNESS.to_string(),
                window: Window::FiveHour,
                source: Source::Probe,
                used_percent: 30.0,
                resets_at: self.clock.now_secs() + HOUR,
                read_at: self.clock.now_secs(),
            }]
        }
    }

    #[test]
    fn a_reading_stamped_when_a_slow_read_ends_is_stored() {
        // Arrange
        let conn =
            crate::db::open_db(&crate::util::scratch_dir("poller-slow").join("usage.db")).unwrap();
        let clock = FakeClock::at(NOW);
        let sources: Vec<Box<dyn LimitsSource>> = vec![Box::new(Slow {
            clock: clock.clone(),
            seconds: 4,
        })];

        // Act
        let stored = store_first_fresh(&conn, &sources, clock.as_ref());

        // Assert
        assert!(stored);
    }

    #[test]
    fn a_source_with_nothing_or_only_a_stale_reading_falls_through_to_the_next() {
        // Arrange
        let stale = 20 * MINUTE;
        let mut rig = rig(
            "poller-fall-through",
            &[
                None,
                Some((Source::File, stale)),
                Some((Source::Rollout, 0)),
            ],
        );

        // Act
        let tick = rig.poller.tick();

        // Assert
        assert_eq!(tick, Tick::Polled { stored: true });
        assert_eq!(rig.shown()[0].source, Source::Rollout);
        assert_eq!((rig.called(0), rig.called(1), rig.called(2)), (1, 1, 1));
    }

    #[test]
    fn when_every_source_fails_nothing_is_stored() {
        // Arrange
        let mut rig = rig(
            "poller-all-fail",
            &[None, Some((Source::File, 20 * MINUTE))],
        );

        // Act
        let tick = rig.poller.tick();

        // Assert
        assert_eq!(tick, Tick::Polled { stored: false });
        assert!(rig.shown().is_empty());
        let stored: i64 = rig
            .reader
            .query_row("SELECT COUNT(*) FROM limits", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, 0);
    }

    #[test]
    fn a_client_heard_from_within_the_activity_window_means_in_use_and_one_second_more_does_not() {
        let window = ACTIVITY_WINDOW_MINUTES * MINUTE;
        for (seconds_ago, polls) in [(0, 1), (5 * MINUTE, 1), (window, 1), (window + 1, 0)] {
            // Arrange
            let mut rig = rig("poller-heartbeat", &[Some((Source::Probe, 0))]);
            rig.heard_from_client(seconds_ago);

            // Act
            rig.poller.tick();

            // Assert
            assert_eq!(rig.called(0), polls, "heard {seconds_ago} seconds ago");
        }
    }

    #[test]
    fn an_open_claude_code_session_means_in_use_until_it_is_six_hours_old() {
        let limit = OPEN_SESSION_MAX_HOURS * HOUR;
        let cases = [
            (Status::Waiting, HARNESS, 2 * HOUR, 1),
            (Status::Working, HARNESS, limit, 1),
            (Status::Working, HARNESS, limit + 1, 0),
            (Status::Stopped, HARNESS, 60, 0),
            (Status::Working, "codex", 60, 0),
        ];
        for (status, harness, seconds_ago, polls) in cases {
            // Arrange
            let mut rig = rig("poller-session", &[Some((Source::Probe, 0))]);
            rig.heard_from_client(HOUR);
            rig.session("s1", harness, status, seconds_ago);

            // Act
            rig.poller.tick();

            // Assert
            assert_eq!(
                rig.called(0),
                polls,
                "{status:?} of {harness} {seconds_ago} seconds ago"
            );
        }
    }

    #[test]
    fn after_a_poll_the_next_one_waits_for_the_whole_interval() {
        // Arrange
        let mut rig = rig("poller-interval", &[Some((Source::Probe, 0))]);
        rig.poller.tick();

        // Act
        rig.clock.advance(INTERVAL - 1);
        rig.heard_from_client(0);
        let early = rig.poller.tick();
        let calls_early = rig.called(0);
        rig.clock.advance(1);
        rig.heard_from_client(0);
        let due = rig.poller.tick();

        // Assert
        assert_eq!((early, calls_early), (Tick::NotDue, 1));
        assert_eq!((due, rig.called(0)), (Tick::Polled { stored: true }, 2));
    }

    #[test]
    fn a_poll_that_found_nothing_is_not_retried_before_the_interval() {
        // Arrange
        let mut rig = rig("poller-no-hammer", &[None]);
        rig.poller.tick();

        // Act
        rig.clock.advance(INTERVAL - 1);
        rig.heard_from_client(0);
        rig.poller.tick();

        // Assert
        assert_eq!(rig.called(0), 1);
    }

    #[test]
    fn a_poll_that_stores_readings_also_prunes_old_session_states() {
        // Arrange
        let mut rig = rig("poller-prune-states", &[Some((Source::Probe, 0))]);
        let stale = SESSION_STATE_KEEP_DAYS * SECONDS_PER_DAY + 1;
        rig.session("stale", HARNESS, Status::Stopped, stale);
        rig.session("live", HARNESS, Status::Working, 0);

        // Act
        let tick = rig.poller.tick();

        // Assert
        let ids: Vec<String> = rig
            .reader
            .prepare("SELECT session_id FROM session_state")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(tick, Tick::Polled { stored: true });
        assert_eq!(ids, vec!["live"]);
    }

    #[test]
    fn an_idle_stretch_does_not_use_up_the_interval() {
        // Arrange
        let mut rig = rig("poller-wake", &[Some((Source::Probe, 0))]);
        rig.heard_from_client(HOUR);
        let quiet = rig.poller.tick();

        // Act
        rig.heard_from_client(0);
        let woken = rig.poller.tick();

        // Assert
        assert_eq!(quiet, Tick::Inactive);
        assert_eq!(woken, Tick::Polled { stored: true });
    }
}
