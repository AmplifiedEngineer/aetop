// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Keeps the view fresh without blocking the screen. A background thread owns
//! the database connection: it ingests new transcript lines and re-reads the
//! store on a timer, and at once when the range or filter changes, with the
//! same ingest `usage --summary` runs. A first read of a large history goes
//! in small batches and the screen shows the partial store as it grows.

use super::account::AccountSel;
use super::data::{self, Data};
use super::machine::MachineSel;
use crate::ingest::IngestStats;
use crate::query::Range;
use crate::read_progress::ReadProgress;
use crate::run::{ingest_added, Paths};
use crate::util::time::now_secs;
use aekit::mailbox::{mailbox, Receiver, Slot, Slotted};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// How often the store is re-read when nothing else asks.
pub const REFRESH_SECONDS: u64 = 5;

pub enum Request {
    /// Show this range and filter now, then keep refreshing them.
    Query {
        range: Range,
        filter: String,
        account: AccountSel,
        machine: MachineSel,
    },
    /// Delete the usage history, then read every transcript again.
    Reset,
}

pub enum Update {
    Data(Box<Data>),
    Error(String),
    /// Files read so far and files to read, while a first read is running;
    /// `None` once it is done.
    Indexing(Option<(usize, usize)>),
}

impl Slotted for Update {
    fn slot(&self) -> Slot {
        match self {
            Update::Indexing(_) => Slot::Progress,
            Update::Data(_) | Update::Error(_) => Slot::View,
        }
    }
}

pub struct Worker {
    requests: Sender<Request>,
    pub(super) updates: Receiver<Update>,
    handle: Option<JoinHandle<()>>,
}

/// How often a partial snapshot is sent while a first read runs.
const PARTIAL_EVERY: Duration = Duration::from_secs(1);

/// The oldest a snapshot gets while the store does not change. It covers what
/// the store does not hold: ages, the day, the limits file and the budgets.
const SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(30);

/// The size and time of the database and its write-ahead log. Any commit
/// changes one of them.
#[derive(Debug, PartialEq, Eq)]
struct StoreStamp([Option<(u64, SystemTime)>; 2]);

impl StoreStamp {
    fn of(db: &Path) -> Self {
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        Self([db, Path::new(&wal)].map(|path| {
            let meta = std::fs::metadata(path).ok()?;
            // Opening the database makes an empty log, which holds no commit.
            (meta.len() > 0).then_some((meta.len(), meta.modified().ok()?))
        }))
    }
}

/// The last snapshot sent: the store it was read from, and when.
struct Shown {
    store: StoreStamp,
    at: Instant,
}

/// Whether the screen needs a new snapshot of `store`.
fn is_due(shown: Option<&Shown>, asked: bool, store: &StoreStamp, now: Instant) -> bool {
    asked
        || shown.is_none_or(|shown| {
            shown.store != *store || now.duration_since(shown.at) >= SNAPSHOT_MAX_AGE
        })
}

/// The range, filter, account and machine a snapshot is read for.
type Query = (Range, String, AccountSel, MachineSel);

/// The name of this machine, `None` when its row cannot be read; the hostname when no name is set.
fn this_machine_name(conn: &crate::util::store::Connection) -> Option<String> {
    let machine = crate::machine::stored(conn).ok().flatten()?;
    Some(
        machine
            .name_or(&crate::machine::current_hostname())
            .to_string(),
    )
}

/// Reads the store into a snapshot.
fn snapshot(conn: &crate::util::store::Connection, paths: &Paths, query: &Query) -> Update {
    crate::history::attach(conn, &crate::history::path(paths));
    match data::load(conn, query.0, &query.1, &query.2, &query.3, now_secs()) {
        Ok(mut d) => {
            if let Some(name) = this_machine_name(conn) {
                d.machines.name_local(&name);
            }
            d.sync = crate::sync_cmd::last_run(conn, &paths.home);
            // A limits failure never hides the rest of the view.
            if let Ok(l) = data::load_limits(conn, paths, query.0, &d.accounts, d.now) {
                d.limits = l;
            }
            Update::Data(Box::new(d))
        }
        Err(e) => Update::Error(e),
    }
}

/// Applies a request: a new query replaces the old one and a reset is noted
/// for the loop to carry out before its next read.
fn apply(request: Request, query: &mut Query, reset: &mut bool) {
    match request {
        Request::Query {
            range,
            filter,
            account,
            machine,
        } => *query = (range, filter, account, machine),
        Request::Reset => *reset = true,
    }
}

impl Worker {
    pub fn spawn(
        paths: Paths,
        range: Range,
        filter: String,
        account: AccountSel,
        machine: MachineSel,
        every: Duration,
    ) -> Worker {
        let (requests, request_rx) = mpsc::channel::<Request>();
        let (update_tx, updates) = mailbox();
        let handle = std::thread::spawn(move || {
            let mut query = (range, filter, account, machine);
            let mut first = true;
            let mut reset = false;
            let mut history = crate::history::Keeper::default();
            let mut progress = ReadProgress::default();
            let mut shown: Option<Shown> = None;
            let mut asked = false;
            loop {
                let conn = match crate::db::open_db(&paths.db) {
                    Ok(c) => c,
                    Err(e) => {
                        if update_tx.send(Update::Error(e)).is_err() {
                            return;
                        }
                        match request_rx.recv_timeout(every) {
                            Ok(request) => apply(request, &mut query, &mut reset),
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                        shown = None;
                        continue;
                    }
                };
                if reset {
                    reset = false;
                    asked = true;
                    progress = ReadProgress::default();
                    let failed = crate::db::reset_usage(&conn).err();
                    let waits = failed.is_some();
                    let update = match failed {
                        Some(e) => Update::Error(e),
                        None => snapshot(&conn, &paths, &query),
                    };
                    if update_tx.send(update).is_err() {
                        return;
                    }
                    // A snapshot sent now would replace the error before it is read.
                    if waits {
                        match request_rx.recv_timeout(every) {
                            Ok(request) => apply(request, &mut query, &mut reset),
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                        shown = None;
                        continue;
                    }
                }
                // Show what the store holds before any ingest, so the screen
                // never waits on a first read of a large history.
                if first {
                    first = false;
                    if update_tx.send(snapshot(&conn, &paths, &query)).is_err() {
                        return;
                    }
                }
                let mut gone = false;
                let mut indexing = false;
                let mut last_sent = Instant::now();
                let ingested = if crate::daemon::collector_ingests(&paths) {
                    Ok(IngestStats::default())
                } else {
                    history.tick(&paths);
                    ingest_added(&paths, &conn, &mut progress, &mut |done, total| {
                        if total == 0 || done == total {
                            return true;
                        }
                        while let Ok(request) = request_rx.try_recv() {
                            apply(request, &mut query, &mut reset);
                            asked = true;
                            last_sent = Instant::now() - PARTIAL_EVERY;
                        }
                        indexing = true;
                        if update_tx
                            .send(Update::Indexing(Some((done, total))))
                            .is_err()
                        {
                            gone = true;
                        }
                        if last_sent.elapsed() >= PARTIAL_EVERY {
                            last_sent = Instant::now();
                            if update_tx.send(snapshot(&conn, &paths, &query)).is_err() {
                                gone = true;
                            }
                        }
                        // A reset stops this read; the loop deletes, then starts over.
                        !gone && !reset
                    })
                };
                if gone || (indexing && update_tx.send(Update::Indexing(None)).is_err()) {
                    return;
                }
                // Read before the snapshot, so a commit during it shows as a change later.
                let store = StoreStamp::of(&paths.db);
                let now = Instant::now();
                if ingested.is_err() || is_due(shown.as_ref(), asked, &store, now) {
                    let update = match ingested {
                        Ok(_) => snapshot(&conn, &paths, &query),
                        Err(e) => Update::Error(e),
                    };
                    // An error replaces the view, so the next good pass must send one.
                    shown = matches!(update, Update::Data(_)).then_some(Shown { store, at: now });
                    asked = false;
                    if update_tx.send(update).is_err() {
                        return;
                    }
                }
                if reset {
                    continue;
                }
                match request_rx.recv_timeout(every) {
                    Ok(request) => {
                        apply(request, &mut query, &mut reset);
                        asked = true;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Worker {
            requests,
            updates,
            handle: Some(handle),
        }
    }

    /// Deletes the usage history and reads the transcripts again.
    pub fn reset(&self) {
        let _ = self.requests.send(Request::Reset);
    }

    pub fn ask(&self, range: Range, filter: &str, account: &AccountSel, machine: &MachineSel) {
        let _ = self.requests.send(Request::Query {
            range,
            filter: filter.to_string(),
            account: account.clone(),
            machine: machine.clone(),
        });
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the request channel ends the loop after its current pass; the
        // handle is dropped without a join so quitting never waits on an ingest.
        drop(self.handle.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::{scratch_paths, within};

    const BOUND: Duration = Duration::from_secs(20);

    #[test]
    fn given_each_update_when_slotted_then_progress_and_view_slots_are_kept_apart() {
        assert_eq!(Update::Indexing(Some((1, 2))).slot(), Slot::Progress);
        assert_eq!(Update::Indexing(None).slot(), Slot::Progress);
        assert_eq!(Update::Error("e".into()).slot(), Slot::View);
    }

    fn count(conn: &crate::util::store::Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn an_idle_pass_leaves_the_store_as_it_was() {
        // Arrange: a store that has read every transcript.
        let mut paths = scratch_paths("worker-idle");
        paths.claude_projects =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/usage/usage");
        let mut progress = ReadProgress::default();
        let mut pass = || {
            let conn = crate::db::open_db(&paths.db).unwrap();
            ingest_added(&paths, &conn, &mut progress, &mut |_, _| true).unwrap();
            StoreStamp::of(&paths.db)
        };
        for _ in 0..3 {
            pass();
        }

        // Act
        let (before, after) = (pass(), pass());

        // Assert
        assert_eq!(before, after);
    }

    #[test]
    fn the_worker_leaves_ingest_to_a_running_collector() {
        // Arrange: transcripts on disk and a collector that holds the lock
        // but reads none of them.
        let mut paths = scratch_paths("worker-defers");
        paths.claude_projects =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/usage/usage");
        let _collector = crate::collector::tests::Running::start(&paths);
        let worker = Worker::spawn(
            paths.clone(),
            Range::All,
            String::new(),
            AccountSel::default(),
            MachineSel::default(),
            Duration::from_millis(200),
        );

        // Act
        std::thread::sleep(Duration::from_secs(2));
        let conn = crate::db::open_db(&paths.db).unwrap();
        let rows = count(&conn, "SELECT COUNT(*) FROM usage_events");
        drop(worker);

        // Assert
        assert_eq!(rows, 0);
    }

    #[test]
    fn a_commit_changes_the_stamp_and_makes_a_snapshot_due() {
        // Arrange
        let paths = scratch_paths("worker-stamp");
        let conn = crate::db::open_db(&paths.db).unwrap();
        let start = Instant::now();
        let shown = Shown {
            store: StoreStamp::of(&paths.db),
            at: start,
        };
        let same = StoreStamp::of(&paths.db);

        // Act
        crate::db::raise_watermark(&conn, "test", 1).unwrap();
        let changed = StoreStamp::of(&paths.db);

        // Assert
        assert!(is_due(None, false, &same, start));
        assert!(!is_due(Some(&shown), false, &same, start));
        assert!(is_due(Some(&shown), true, &same, start));
        assert!(is_due(Some(&shown), false, &changed, start));
        assert!(is_due(Some(&shown), false, &same, start + SNAPSHOT_MAX_AGE));
    }

    #[test]
    fn a_reset_deletes_the_stored_history_and_reads_the_transcripts_again() {
        // Arrange: a store read once from the transcripts, plus a row no transcript holds.
        let mut paths = scratch_paths("worker-reset");
        paths.claude_projects =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/usage/usage");
        let worker = Worker::spawn(
            paths.clone(),
            Range::All,
            String::new(),
            AccountSel::default(),
            MachineSel::default(),
            Duration::from_secs(1),
        );
        let conn = crate::db::open_db(&paths.db).unwrap();
        let rows = "SELECT COUNT(*) FROM usage_events";
        assert!(within(BOUND, || count(&conn, rows) > 0));
        let real = count(&conn, rows);
        assert!(within(BOUND, || {
            count(
                &conn,
                "SELECT COUNT(*) FROM usage_watermarks WHERE source = 'claude-code'",
            ) == 1
        }));
        conn.execute(
            "INSERT INTO usage_events (event_id, timestamp, session_id, account, model, effort,
                repo, branch, input_tokens, output_tokens, cache_creation_tokens,
                cache_read_tokens, cost_usd)
             VALUES ('stale', 1, 's', 'a', 'm', '', 'r', 'b', 1, 1, 0, 0, 1.0)",
            [],
        )
        .unwrap();

        // Act
        worker.reset();

        // Assert: the stale row is gone and the transcripts fill the store again.
        let stale = "SELECT COUNT(*) FROM usage_events WHERE event_id = 'stale'";
        assert!(within(BOUND, || count(&conn, stale) == 0));
        assert!(within(BOUND, || count(&conn, rows) == real));
    }
}
