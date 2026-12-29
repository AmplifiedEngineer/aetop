// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Reads what the Session details panel shows. The store and the transcripts
//! are read on threads, so moving through the sessions never waits on them, and
//! the figures never wait on a long transcript. The live sessions are read
//! ahead, so selecting one shows it at once.

use super::app::App;
use super::layout::PanelId;
use super::session_details::{Activity, SessionDetails};
use crate::run::Paths;
use crate::util::store::Connection;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// How long a read waits on a writer before it gives up.
const READ_WAIT: Duration = Duration::from_millis(300);
/// The reads that run ahead at once. A transcript can be over 100 MB.
const AHEAD: usize = 3;
/// All reads that run at once, with room for the selected session.
const READS: usize = AHEAD + 2;
/// The sessions kept before the ones no longer wanted are dropped.
const KEPT: usize = 32;

/// A session with what was read for it, or why nothing was.
pub type Loaded = (String, Result<SessionDetails, String>);

/// A session with what its transcript shows, or why nothing was read.
pub type LoadedActivity = (String, Result<Activity, String>);

/// The snapshot on the screen and the account its figures belong to.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    account: Option<String>,
    at: i64,
}

/// What was read for one session.
#[derive(Default)]
struct Kept {
    details: Option<(Snapshot, Result<SessionDetails, String>)>,
    /// With the newest message of the session when its transcript was read.
    activity: Option<(i64, Result<Activity, String>)>,
}

impl Kept {
    fn last(&self) -> Option<i64> {
        let (_, details) = self.details.as_ref()?;
        details.as_ref().ok().map(|d| d.last)
    }
}

enum Answer {
    Details(Snapshot, Box<Result<SessionDetails, String>>),
    Activity(i64, Result<Activity, String>),
}

/// What a read is for: the figures of a snapshot, or the transcript up to a
/// message.
#[derive(Clone)]
enum Asked {
    Details(Snapshot),
    Activity(i64),
}

impl Asked {
    /// The answer of a thread that ended without one, so it does not run again.
    fn unanswered(self) -> Answer {
        let why = "The session could not be read.".to_string();
        match self {
            Asked::Details(at) => Answer::Details(at, Box::new(Err(why))),
            Asked::Activity(last) => Answer::Activity(last, Err(why)),
        }
    }
}

/// A read on its way.
struct Read {
    id: String,
    asked: Asked,
    reply: Receiver<Answer>,
}

fn calls(conn: &Connection, id: &str, kind: crate::ToolKind) -> Result<Vec<(String, u64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, COUNT(*) FROM tool_invocation_events
             WHERE session_id = ?1 AND kind = ?2 GROUP BY name ORDER BY COUNT(*) DESC, name",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([id, kind.as_str()], |r| {
            Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs()))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

fn read(paths: &Paths, id: &str, account: Option<&str>) -> Result<SessionDetails, String> {
    let conn = crate::db::open_read_only(&paths.db, READ_WAIT)?;
    let mut events = crate::db::load_usage_events_of_sessions(&conn, &[id.to_string()])?;
    super::account::keep(&mut events, account);
    let mut details = SessionDetails::of(&events)
        .ok_or("This machine does not have the messages of the session.")?;
    details.agents = calls(&conn, id, crate::ToolKind::Agent)?;
    details.skills = calls(&conn, id, crate::ToolKind::Skill)?;
    details.insights = crate::insights::read(paths, id);
    Ok(details)
}

/// Reads the selected session, and the live ones ahead of it.
pub(super) struct Reader {
    paths: Paths,
    kept: HashMap<String, Kept>,
    reads: Vec<Read>,
    /// The session whose reads are on `app`.
    shown: Option<String>,
}

impl Reader {
    pub(super) fn new(paths: Paths) -> Reader {
        Reader {
            paths,
            kept: HashMap::new(),
            reads: Vec::new(),
            shown: None,
        }
    }

    /// Whether a read is on its way.
    pub(super) fn busy(&self) -> bool {
        !self.reads.is_empty()
    }

    /// Puts the reads of the selected session on `app` and starts the next
    /// ones. True when `app` changed.
    pub(super) fn poll(&mut self, app: &mut App) -> bool {
        let answered = self.collect();
        let Some(now) = snapshot(app) else {
            return false;
        };
        let selected = on_the_tab(app).then(|| app.selected_session()).flatten();
        let live = live_sessions(app);
        let changed = selected
            .as_ref()
            .is_some_and(|id| self.show(app, id, &answered));
        if let Some(id) = &selected {
            self.refresh(id, &now);
        }
        for id in &live {
            self.read_ahead(id, &now);
        }
        if self.kept.len() > KEPT {
            self.kept
                .retain(|id, _| selected.as_ref() == Some(id) || live.contains(id));
        }
        changed
    }

    /// Keeps the answers that came and says which sessions they are of.
    fn collect(&mut self) -> Vec<String> {
        let mut answered = Vec::new();
        let kept = &mut self.kept;
        self.reads.retain(|read| {
            let answer = match read.reply.try_recv() {
                Ok(answer) => answer,
                Err(TryRecvError::Disconnected) => read.asked.clone().unanswered(),
                Err(TryRecvError::Empty) => return true,
            };
            let of = kept.entry(read.id.clone()).or_default();
            match answer {
                Answer::Details(at, details) => of.details = Some((at, *details)),
                Answer::Activity(last, activity) => of.activity = Some((last, activity)),
            }
            answered.push(read.id.clone());
            false
        });
        answered
    }

    fn show(&mut self, app: &mut App, id: &String, answered: &[String]) -> bool {
        if self.shown.as_ref() == Some(id) && !answered.contains(id) {
            return false;
        }
        let Some(kept) = self.kept.get(id) else {
            return false;
        };
        let details = kept.details.as_ref();
        app.session = details.map(|(_, details)| (id.clone(), details.clone()));
        let activity = kept.activity.as_ref();
        app.session_activity = activity.map(|(_, activity)| (id.clone(), activity.clone()));
        self.shown = Some(id.clone());
        true
    }

    /// Reads session `id` when the screen has newer data than what was read.
    fn refresh(&mut self, id: &str, now: &Snapshot) {
        let kept = self.kept.get(id);
        let details = kept.and_then(|k| k.details.as_ref());
        if details.is_none_or(|(at, _)| at != now) {
            self.read_details(id, now, READS);
        }
        let kept = self.kept.get(id);
        if let Some(last) = kept.and_then(Kept::last) {
            let activity = kept.and_then(|k| k.activity.as_ref());
            if activity.is_none_or(|(at, _)| *at != last) {
                self.read_activity(id, last, READS);
            }
        }
    }

    /// Reads session `id` once. Selecting it brings it up to date.
    fn read_ahead(&mut self, id: &str, now: &Snapshot) {
        let kept = self.kept.get(id);
        let details = kept.and_then(|k| k.details.as_ref());
        if details.is_none_or(|(at, _)| at.account != now.account) {
            self.read_details(id, now, AHEAD);
        } else if let Some(last) = kept.and_then(Kept::last) {
            if kept.is_some_and(|k| k.activity.is_none()) {
                self.read_activity(id, last, AHEAD);
            }
        }
    }

    fn read_details(&mut self, id: &str, now: &Snapshot, room: usize) {
        let (paths, of, now) = (self.paths.clone(), id.to_string(), now.clone());
        self.start(id, Asked::Details(now.clone()), room, move || {
            let details = read(&paths, &of, now.account.as_deref());
            Answer::Details(now, Box::new(details))
        });
    }

    fn read_activity(&mut self, id: &str, last: i64, room: usize) {
        let (paths, of) = (self.paths.clone(), id.to_string());
        self.start(id, Asked::Activity(last), room, move || {
            let marked = crate::conversation::read_marked(&paths, &of);
            Answer::Activity(last, marked.map(|m| Activity::of(&m)))
        });
    }

    /// Runs `work` on a thread, unless the same read or `room` others are on
    /// their way. The next poll asks again.
    fn start(
        &mut self,
        id: &str,
        asked: Asked,
        room: usize,
        work: impl FnOnce() -> Answer + Send + 'static,
    ) {
        let kind = std::mem::discriminant(&asked);
        let same = |r: &Read| r.id == id && std::mem::discriminant(&r.asked) == kind;
        if self.reads.len() >= room || self.reads.iter().any(same) {
            return;
        }
        let (tx, reply) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        self.reads.push(Read {
            id: id.to_string(),
            asked,
            reply,
        });
    }
}

fn snapshot(app: &App) -> Option<Snapshot> {
    let data = app.data.as_ref()?;
    Some(Snapshot {
        account: data.accounts.key.clone(),
        at: data.now,
    })
}

fn on_the_tab(app: &App) -> bool {
    app.tab_ids().contains(&PanelId::Session)
}

/// The live sessions, none when no tab shows the details of a session.
fn live_sessions(app: &App) -> Vec<String> {
    let mut tabs = app.layout.tabs.iter();
    if !tabs.any(|t| t.panels.contains(&PanelId::Session)) {
        return Vec::new();
    }
    let live = app.data.iter().flat_map(|d| &d.live.active);
    live.map(|s| s.id.clone()).take(KEPT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::data::Data;
    use crate::tui::layout::Layout;
    use crate::{ToolKind, UsageEvent};

    const NOW: i64 = 1_788_400_000;

    fn event(id: &str, ts: i64) -> UsageEvent {
        UsageEvent {
            event_id: format!("{ts}{id}"),
            timestamp: ts,
            session_id: id.into(),
            account: "a".into(),
            agent: "claude-code".into(),
            model: "claude-opus-5".into(),
            repo: "alpha".into(),
            branch: "main".into(),
            input_tokens: 10,
            ..UsageEvent::default()
        }
    }

    /// A store with live sessions, the first of them the newest.
    struct Store {
        dir: std::path::PathBuf,
        conn: Connection,
        paths: Paths,
    }

    impl Store {
        fn with(name: &str, ids: &[&str]) -> Store {
            let dir = crate::util::scratch_dir(name);
            let mut paths = Paths::from_home(&dir);
            paths.db = dir.join("usage.db");
            let conn = crate::db::open_db(&paths.db).unwrap();
            for (age, id) in (1..).zip(ids) {
                crate::db::upsert_usage_event(&conn, &event(id, NOW - age)).unwrap();
            }
            Store { dir, conn, paths }
        }

        fn show(&self, app: &mut App, now: i64) {
            let live = crate::query::load_live(&self.conn, now, Default::default()).unwrap();
            app.data = Some(Data::build(&[], live, now, app.range, ""));
        }

        fn app(&self, layout: &str) -> App {
            let mut app = App::new(crate::query::Range::All);
            app.layout = Layout::parse(layout).unwrap();
            self.show(&mut app, NOW);
            app
        }
    }

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Polls until nothing is on its way and nothing is left to ask.
    fn settle(reader: &mut Reader, app: &mut App) {
        const TRIES: usize = 500;
        for _ in 0..TRIES {
            reader.poll(app);
            if !reader.busy() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the reads never ended");
    }

    #[test]
    fn the_reader_loads_the_selected_session_with_the_agents_it_called() {
        // Arrange
        let store = Store::with("session-reader-selected", &["one"]);
        for id in ["1", "2"] {
            let call = crate::ToolInvocationEvent {
                event_id: id.into(),
                timestamp: NOW - 60,
                session_id: "one".into(),
                account: "a".into(),
                kind: ToolKind::Agent,
                name: "Explore".into(),
            };
            crate::db::insert_tool_event(&store.conn, &call).unwrap();
        }
        let mut app = store.app("A=live");
        let mut reader = Reader::new(store.paths.clone());

        // Act
        let without_the_panel = (reader.poll(&mut app), reader.busy());
        app.layout = Layout::parse("A=live,session.details").unwrap();
        settle(&mut reader, &mut app);

        // Assert
        assert_eq!(without_the_panel, (false, false));
        assert!(
            !reader.poll(&mut app) && !reader.busy(),
            "one read of each kind is enough"
        );
        let (of, activity) = app.session_activity.unwrap();
        assert!(of == "one" && activity.is_err(), "there is no transcript");
        let (id, details) = app.session.unwrap();
        let details = details.unwrap();
        assert_eq!((id.as_str(), details.messages), ("one", 1));
        assert_eq!(details.agents, [("Explore".to_string(), 2)]);
        assert!(details.skills.is_empty());
    }

    #[test]
    fn the_live_sessions_are_read_before_they_are_selected() {
        // Arrange: more sessions than reads at once, and the details on a
        // tab that is not open.
        let ids = ["a", "b", "c", "d", "e", "f", "g"];
        let store = Store::with("session-reader-ahead", &ids);
        let mut app = store.app("A=spend;B=live,session.details");
        let mut reader = Reader::new(store.paths.clone());

        // Act
        reader.poll(&mut app);
        let at_once = reader.reads.len();
        settle(&mut reader, &mut app);
        let before_the_tab = app.session.is_some();
        app.tab = 1;
        let first = app.selected_session().unwrap();
        let changed = reader.poll(&mut app);

        // Assert
        assert_eq!(at_once, AHEAD);
        assert!(!before_the_tab);
        for id in ids {
            let kept = &reader.kept[id];
            assert!(kept.last().is_some() && kept.activity.is_some(), "{id}");
        }
        assert!(changed, "no wait for the first look");
        assert_eq!(app.session.as_ref().unwrap().0, first);
        assert!(!reader.busy(), "what was read ahead is still current");
    }

    #[test]
    fn newer_data_is_read_again_for_the_selected_session_only() {
        // Arrange
        let store = Store::with("session-reader-newer", &["one", "two"]);
        let mut app = store.app("A=live,session.details");
        let mut reader = Reader::new(store.paths.clone());
        settle(&mut reader, &mut app);
        let selected = app.selected_session().unwrap();
        let other = if selected == "one" { "two" } else { "one" };

        // Act
        for id in ["one", "two"] {
            crate::db::upsert_usage_event(&store.conn, &event(id, NOW + 5)).unwrap();
        }
        store.show(&mut app, NOW + 10);
        settle(&mut reader, &mut app);

        // Assert
        assert_eq!(reader.kept[&selected].last(), Some(NOW + 5));
        assert!(reader.kept[other].last() < Some(NOW));
        assert_eq!(app.session.unwrap().1.unwrap().messages, 2);
    }

    #[test]
    fn a_read_that_ends_without_an_answer_says_so_and_does_not_run_again() {
        let store = Store::with("session-reader-panic", &["one"]);
        let mut app = store.app("A=live,session.details");
        let mut reader = Reader::new(store.paths.clone());
        let (tx, reply) = std::sync::mpsc::channel();
        reader.reads.push(Read {
            id: "one".into(),
            asked: Asked::Details(snapshot(&app).unwrap()),
            reply,
        });
        drop(tx);

        let changed = reader.poll(&mut app);

        assert!(changed && !reader.busy());
        assert!(app.session.unwrap().1.is_err());
    }
}
