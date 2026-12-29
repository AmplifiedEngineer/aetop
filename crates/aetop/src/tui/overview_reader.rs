// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Reads what the Insights panels show, on a thread and only while a tab with
//! one of them is open: it goes over every message of the range.

use super::account;
use super::app::App;
use super::data::matches;
use super::layout::PanelId;
use crate::overview::Overview;
use crate::query::{in_range, Range};
use crate::run::Paths;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// How long a read waits on a writer before it gives up.
const READ_WAIT: Duration = Duration::from_millis(300);
/// The oldest an overview gets, in seconds, while its range stays the same.
const MAX_AGE: i64 = 60;

/// What the snapshot on the screen was read for.
#[derive(Debug, Clone, PartialEq)]
struct Query {
    range: Range,
    filter: String,
    account: Option<String>,
    zone: crate::tz::Zone,
}

type Answer = Result<Overview, String>;

pub(super) struct Reader {
    paths: Paths,
    /// The overview on `app` and the time of the snapshot it was read for.
    shown: Option<(Query, i64)>,
    on_its_way: Option<(Query, i64, Receiver<Answer>)>,
}

fn read(paths: &Paths, query: &Query, now: i64) -> Answer {
    let conn = crate::db::open_read_only(&paths.db, READ_WAIT)?;
    let mut events = match query.range.days(now) {
        Some((first, _)) => crate::db::load_usage_events_since(&conn, crate::tz::day_start(first))?,
        None => crate::db::load_usage_events(&conn)?,
    };
    account::keep(&mut events, query.account.as_deref());
    events.retain(|e| matches(e, &query.filter));
    let (events, _) = in_range(&events, &[], now, query.range);
    crate::overview::read(paths, &events)
}

impl Reader {
    pub(super) fn new(paths: Paths) -> Reader {
        Reader {
            paths,
            shown: None,
            on_its_way: None,
        }
    }

    /// Whether a read is on its way.
    pub(super) fn busy(&self) -> bool {
        self.on_its_way.is_some()
    }

    /// Puts a finished read on `app` and starts the next one when it is due.
    /// True when `app` changed.
    pub(super) fn poll(&mut self, app: &mut App) -> bool {
        let Some(data) = &app.data else {
            return false;
        };
        let now = data.now;
        let query = Query {
            range: data.range,
            filter: data.filter.clone(),
            account: data.accounts.key.clone(),
            zone: crate::tz::current(),
        };
        let mut changed = self.collect(app, &query);
        if self.shown.as_ref().is_some_and(|(of, _)| *of != query) {
            self.shown = None;
            app.overview = None;
            changed = true;
        }
        let due = self
            .shown
            .as_ref()
            .is_none_or(|(_, at)| now - at >= MAX_AGE);
        let on_the_tab = app.tab_ids().iter().copied().any(PanelId::shows_overview);
        if due && on_the_tab && !self.busy() {
            self.start(query, now);
        }
        changed
    }

    /// Takes the answer that came. One for another range is dropped.
    fn collect(&mut self, app: &mut App, query: &Query) -> bool {
        let Some((of, at, reply)) = self.on_its_way.take() else {
            return false;
        };
        let answer = match reply.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Disconnected) => Err("The insights could not be read.".to_string()),
            Err(TryRecvError::Empty) => {
                self.on_its_way = Some((of, at, reply));
                return false;
            }
        };
        if of != *query {
            return false;
        }
        app.show_overview(answer);
        self.shown = Some((of, at));
        true
    }

    fn start(&mut self, query: Query, now: i64) {
        let (tx, reply) = std::sync::mpsc::channel();
        let (paths, of) = (self.paths.clone(), query.clone());
        std::thread::spawn(move || {
            let _ = tx.send(read(&paths, &of, now));
        });
        self.on_its_way = Some((query, now, reply));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::data::Data;
    use crate::tui::layout::Layout;
    use crate::util::store::Connection;
    use crate::UsageEvent;

    const NOW: i64 = 1_788_400_000;
    const DAY: i64 = 86_400;

    struct Store {
        conn: Connection,
        paths: Paths,
    }

    impl Store {
        fn with(name: &str, events: &[(&str, i64, f64)]) -> Store {
            let dir = crate::util::scratch_dir(name);
            let mut paths = Paths::from_home(&dir);
            paths.db = dir.join("usage.db");
            let conn = crate::db::open_db(&paths.db).unwrap();
            let store = Store { conn, paths };
            for event in events {
                store.add(event);
            }
            store
        }

        fn add(&self, (session, at, cost_usd): &(&str, i64, f64)) {
            let event = UsageEvent {
                event_id: format!("{session}{at}"),
                timestamp: *at,
                session_id: (*session).into(),
                model: "a-model-with-no-price".into(),
                repo: format!("repo-{session}"),
                input_tokens: 10,
                cost_usd: *cost_usd,
                ..UsageEvent::default()
            };
            crate::db::upsert_usage_event(&self.conn, &event).unwrap();
        }
    }

    fn show(app: &mut App, now: i64, range: Range, filter: &str) {
        app.refresh(Data::build(&[], Default::default(), now, range, filter));
    }

    fn settle(reader: &mut Reader, app: &mut App) {
        const TRIES: usize = 500;
        for _ in 0..TRIES {
            reader.poll(app);
            if !reader.busy() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the read never ended");
    }

    fn sessions(app: &App) -> Vec<&str> {
        let overview = app.overview.as_ref().unwrap().as_ref().unwrap();
        let mut ids: Vec<_> = overview.sessions.iter().map(|s| s.id.as_str()).collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn only_a_tab_with_an_insights_panel_starts_a_read() {
        let store = Store::with("overview-reader-tab", &[("a", NOW, 1.0)]);
        let mut app = App::new(Range::All);
        let mut reader = Reader::new(store.paths.clone());
        show(&mut app, NOW, Range::All, "");

        app.layout = Layout::parse("A=spend").unwrap();
        assert!(!reader.poll(&mut app) && !reader.busy());
        app.layout = Layout::parse("A=insights.savings").unwrap();
        settle(&mut reader, &mut app);

        assert_eq!(sessions(&app), ["a"]);
    }

    #[test]
    fn the_overview_follows_the_range_and_the_filter() {
        let old = NOW - 20 * DAY;
        let store = Store::with(
            "overview-reader-query",
            &[("a", NOW, 1.0), ("b", NOW, 1.0), ("old", old, 1.0)],
        );
        let mut app = App::new(Range::All);
        app.layout = Layout::parse("A=insights.sessions").unwrap();
        let mut reader = Reader::new(store.paths.clone());
        let mut seen = Vec::new();

        for (range, filter) in [
            (Range::All, ""),
            (Range::LastDays(7), ""),
            (Range::All, "repo-a"),
        ] {
            show(&mut app, NOW, range, filter);
            settle(&mut reader, &mut app);
            seen.push(sessions(&app).join(" "));
        }

        assert_eq!(seen, ["a b old", "a b", "a"]);
    }

    #[test]
    fn an_answer_for_another_range_is_not_shown() {
        let store = Store::with("overview-reader-late", &[("a", NOW, 1.0)]);
        let mut app = App::new(Range::All);
        app.layout = Layout::parse("A=insights.sessions").unwrap();
        let mut reader = Reader::new(store.paths.clone());
        show(&mut app, NOW, Range::All, "");
        reader.poll(&mut app);

        show(&mut app, NOW, Range::All, "nothing has this name");
        settle(&mut reader, &mut app);

        assert!(sessions(&app).is_empty());
    }

    #[test]
    fn the_overview_is_read_again_after_a_minute_and_keeps_the_selection() {
        // Arrange
        let store = Store::with("overview-reader-age", &[("a", NOW, 5.0), ("b", NOW, 1.0)]);
        let mut app = App::new(Range::All);
        app.layout = Layout::parse("A=insights.sessions").unwrap();
        app.focus = super::super::sort::Panel::TopSessions;
        let mut reader = Reader::new(store.paths.clone());
        show(&mut app, NOW, Range::All, "");
        settle(&mut reader, &mut app);
        let first = app.selected_session();
        store.add(&("c", NOW, 9.0));

        // Act
        show(&mut app, NOW + MAX_AGE - 1, Range::All, "");
        settle(&mut reader, &mut app);
        let too_soon = sessions(&app).len();
        show(&mut app, NOW + MAX_AGE, Range::All, "");
        settle(&mut reader, &mut app);

        // Assert
        assert_eq!((too_soon, sessions(&app).len()), (2, 3));
        assert_eq!(first.as_deref(), Some("a"));
        assert_eq!(
            app.selected_session(),
            first,
            "a new first row moves it down"
        );
    }
}
