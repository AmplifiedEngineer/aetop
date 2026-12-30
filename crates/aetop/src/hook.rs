// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop hook <event>`: what a harness runs at a session event. It makes
//! sure a collector runs, tells it the harness is in use and records the
//! session's state. It never waits on the collector and never reports a
//! failure, because a hook that fails or hangs would hurt the session it
//! only watches.

use crate::collector::{read_state, state_path};
use crate::daemon::{self, EnsureOpts};
use crate::harness::{claude_code, codex};
use crate::heartbeat::{self, Heartbeat, HEARTBEAT_TIMEOUT};
use crate::run::Paths;
use crate::session_state::{self, Status};
use crate::util::time::{Clock, SharedClock};
use std::io::{IsTerminal, Read};
use std::process::{Command, Stdio};
use std::time::Duration;

/// When set to `1`, a probe such as the `/usage` run is calling, and the hook
/// must not count it as a session.
pub const PROBE_VAR: &str = "AETOP_PROBE";
pub const PROBE_ON: &str = "1";
/// Marks another program's argv in the hook's arguments, which the hook starts.
pub const CHAIN_FLAG: &str = "--then";
/// The key that names the session in Claude Code's hook JSON, then in Codex's
/// notify JSON.
const SESSION_KEYS: [&str; 2] = ["session_id", "thread-id"];
/// The most of the hook JSON that is read.
const MAX_STDIN_BYTES: u64 = 1024 * 1024;

/// The key of Claude Code's `SessionStart` JSON that says what started it, and
/// its value for a compaction.
const SOURCE_KEY: &str = "source";
const SOURCE_COMPACT: &str = "compact";

/// The events a harness reports. Claude Code reports `stop` at the end of each
/// turn and `end` when the session closes. Codex calls its `notify` program
/// once per finished turn, so `turn` is Codex's event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Start,
    Prompt,
    Stop,
    Waiting,
    End,
    Turn,
}

impl Event {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "start" => Some(Self::Start),
            "prompt" => Some(Self::Prompt),
            "stop" => Some(Self::Stop),
            "waiting" => Some(Self::Waiting),
            "end" => Some(Self::End),
            "turn" => Some(Self::Turn),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Prompt => "prompt",
            Self::Stop => "stop",
            Self::Waiting => "waiting",
            Self::End => "end",
            Self::Turn => "turn",
        }
    }

    fn status(self) -> Status {
        match self {
            Self::Prompt => Status::Working,
            Self::Start | Self::Stop | Self::Waiting | Self::Turn => Status::Waiting,
            Self::End => Status::Stopped,
        }
    }

    fn harness(self) -> &'static str {
        match self {
            Self::Turn => codex::ID,
            Self::Start | Self::Prompt | Self::Stop | Self::Waiting | Self::End => claude_code::ID,
        }
    }
}

/// Starts a collector when none runs, and does not wait for it to come up.
pub trait CollectorStarter {
    fn start(&self, paths: &Paths);
}

/// Starts the real collector through the one lock and spawn stamp every
/// aetop command shares.
pub struct RealStarter;

impl CollectorStarter for RealStarter {
    fn start(&self, paths: &Paths) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let _ = daemon::ensure(
            paths,
            &exe,
            EnsureOpts {
                wait: Duration::ZERO,
                probe: false,
                stop_budget: Duration::ZERO,
                may_kill: false,
            },
        );
    }
}

pub struct Hook<'a> {
    paths: &'a Paths,
    clock: SharedClock,
    starter: &'a dyn CollectorStarter,
    heartbeat_timeout: Duration,
    probing: bool,
}

impl<'a> Hook<'a> {
    pub fn new(
        paths: &'a Paths,
        clock: SharedClock,
        starter: &'a dyn CollectorStarter,
        heartbeat_timeout: Duration,
        probing: bool,
    ) -> Self {
        Self {
            paths,
            clock,
            starter,
            heartbeat_timeout,
            probing,
        }
    }

    /// The steps for one event: ensure the collector, post the heartbeat, then
    /// record the session state. A step that fails is skipped, and nothing is
    /// printed or returned.
    pub fn run(&self, event: &str, args: &[String], stdin: &mut dyn Read) {
        let Some(event) = Event::parse(event).filter(|_| !self.probing) else {
            return;
        };
        let payload = payload(args, stdin);
        let session_id = payload.as_ref().and_then(session_id);
        // A session that closes gives the collector nothing more to receive.
        if event != Event::End {
            self.starter.start(self.paths);
        }
        self.post_heartbeat(event, session_id.as_deref());
        // A compaction can come in the middle of a turn, so the state stays.
        let compacted = event == Event::Start && payload.as_ref().is_some_and(is_compaction);
        if let Some(session_id) = session_id.filter(|_| !compacted) {
            self.record_state(event, &session_id);
        }
    }

    fn post_heartbeat(&self, event: Event, session_id: Option<&str>) {
        let Some(collector) =
            read_state(&state_path(self.paths)).filter(|s| s.pid != 0 && s.port != 0)
        else {
            return;
        };
        let beat = Heartbeat {
            harness: event.harness().to_string(),
            session_id: session_id.map(str::to_string),
            event: Some(event.name().to_string()),
        };
        let _ = heartbeat::post(&collector, &beat, self.heartbeat_timeout);
    }

    /// Writes only to a database that exists: the collector creates it.
    fn record_state(&self, event: Event, session_id: &str) {
        let _ = session_state::record(
            &self.paths.db,
            session_id,
            event.harness(),
            event.status(),
            self.clock.now_secs(),
        );
    }
}

/// The JSON the hook was given. Codex passes its notify JSON as the
/// last argument, so that wins when it parses; Claude Code sends its hook JSON
/// on stdin.
fn payload(args: &[String], stdin: &mut dyn Read) -> Option<serde_json::Value> {
    args.last()
        .and_then(|arg| serde_json::from_str::<serde_json::Value>(arg).ok())
        .filter(serde_json::Value::is_object)
        .or_else(|| read_json(stdin))
}

fn is_compaction(payload: &serde_json::Value) -> bool {
    payload.get(SOURCE_KEY).and_then(|v| v.as_str()) == Some(SOURCE_COMPACT)
}

fn session_id(payload: &serde_json::Value) -> Option<String> {
    SESSION_KEYS
        .iter()
        .find_map(|key| payload.get(key)?.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

fn read_json(stdin: &mut dyn Read) -> Option<serde_json::Value> {
    let mut text = String::new();
    stdin.take(MAX_STDIN_BYTES).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// The hook as `aetop hook <event>` runs it: the real clock, collector and
/// stdin. A terminal is never read, because it has no end.
pub fn run_from_command_line(paths: &Paths, event: &str, args: &[String]) {
    start_chained(args);
    let probing = std::env::var(PROBE_VAR).is_ok_and(|v| v == PROBE_ON);
    Hook::new(
        paths,
        crate::util::time::SharedClock::Wall,
        &RealStarter,
        HEARTBEAT_TIMEOUT,
        probing,
    )
    .run(event, args, &mut stdin_source());
}

/// Starts the program named after `CHAIN_FLAG` with every argument that follows,
/// which ends with the JSON Codex adds. Nothing waits for it, so neither
/// program can delay or fail the other.
fn start_chained(args: &[String]) {
    let [flag, program, rest @ ..] = args else {
        return;
    };
    if flag != CHAIN_FLAG {
        return;
    }
    let _ = Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Stdin as the hook reads it: empty when it is a terminal.
fn stdin_source() -> Box<dyn Read> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        Box::new(std::io::empty())
    } else {
        Box::new(stdin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::{state_path, State};
    use crate::heartbeat::test_endpoint::Recorder;
    use crate::run::Paths;
    use crate::util::store::Connection;
    use crate::util::time::{FakeClock, SharedClock};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    const NOW: i64 = 1_000_000;
    const TIMEOUT: Duration = Duration::from_secs(2);
    const SESSION: &str = r#"{"session_id":"s1","cwd":"/work"}"#;
    const MINUTE: i64 = 60;

    /// Counts collector starts instead of making any.
    #[derive(Default)]
    struct CountingStarter(AtomicUsize);

    impl CountingStarter {
        fn starts(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl CollectorStarter for CountingStarter {
        fn start(&self, _paths: &Paths) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A scratch home with a collector.json that names a recording endpoint.
    struct Fixture {
        paths: Paths,
        clock: Arc<FakeClock>,
        endpoint: Recorder,
        starter: CountingStarter,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let home = crate::util::scratch_dir(tag);
            std::fs::create_dir_all(crate::config::root(&home)).unwrap();
            let paths = Paths::from_home(&home);
            let endpoint = Recorder::start();
            let state = State {
                pid: 1,
                port: endpoint.port,
                token: "tok".into(),
                ..State::default()
            };
            std::fs::write(state_path(&paths), serde_json::to_string(&state).unwrap()).unwrap();
            Self {
                paths,
                clock: FakeClock::at(NOW),
                endpoint,
                starter: CountingStarter::default(),
            }
        }

        fn with_usage_db(self) -> Self {
            drop(crate::db::open_db(&self.paths.db).unwrap());
            self
        }

        fn run_with(&self, event: &str, stdin: &str, probing: bool) {
            self.run_with_args(event, &[], stdin, probing);
        }

        fn run_with_args(&self, event: &str, args: &[&str], stdin: &str, probing: bool) {
            let clock: SharedClock = self.clock.clone().into();
            let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
            Hook::new(&self.paths, clock, &self.starter, TIMEOUT, probing).run(
                event,
                &args,
                &mut stdin.as_bytes(),
            );
        }

        fn run(&self, event: &str, stdin: &str) {
            self.run_with(event, stdin, false);
        }

        fn rows(&self) -> Vec<(String, String, String, i64)> {
            if !self.paths.db.is_file() {
                return Vec::new();
            }
            let conn = Connection::open(&self.paths.db).unwrap();
            conn.prepare("SELECT session_id, harness, state, updated_at FROM session_state")
                .and_then(|mut stmt| {
                    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    #[test]
    fn each_event_posts_one_heartbeat_and_records_the_session_state() {
        let cases = [
            ("start", "claude-code", "waiting"),
            ("prompt", "claude-code", "working"),
            ("turn", "codex", "waiting"),
            ("waiting", "claude-code", "waiting"),
            ("stop", "claude-code", "waiting"),
            ("end", "claude-code", "stopped"),
        ];
        for (event, harness, state) in cases {
            // Arrange
            let f = Fixture::new("hook-events").with_usage_db();

            // Act
            f.run(event, SESSION);

            // Assert
            let beats = f.endpoint.requests();
            assert_eq!(beats.len(), 1, "{event}");
            let expected =
                format!(r#"{{"harness":"{harness}","session_id":"s1","event":"{event}"}}"#);
            assert!(beats[0].ends_with(&expected), "{event}: {}", beats[0]);
            assert_eq!(
                f.rows(),
                [("s1".into(), harness.into(), state.into(), NOW)],
                "{event}"
            );
            assert_eq!(f.starter.starts(), usize::from(event != "end"), "{event}");
        }
    }

    #[test]
    fn a_later_event_of_the_same_session_replaces_its_row() {
        // Arrange
        let f = Fixture::new("hook-upsert").with_usage_db();
        f.run("start", SESSION);
        f.clock.advance(5 * MINUTE);

        // Act
        f.run("end", SESSION);

        // Assert
        assert_eq!(
            f.rows(),
            [(
                "s1".into(),
                "claude-code".into(),
                "stopped".into(),
                NOW + 300
            )]
        );
    }

    #[test]
    fn a_session_works_during_each_turn_and_stops_only_when_it_closes() {
        // Arrange
        let f = Fixture::new("hook-turns").with_usage_db();
        let events = [
            "start", "prompt", "stop", "prompt", "waiting", "stop", "end",
        ];

        // Act
        let states = events.map(|event| {
            f.run(event, SESSION);
            f.rows().remove(0).2
        });

        // Assert
        let expected = [
            "waiting", "working", "waiting", "working", "waiting", "waiting", "stopped",
        ];
        assert_eq!(states, expected);
    }

    #[test]
    fn a_compaction_leaves_the_state_of_the_turn_it_interrupts() {
        // Arrange
        let f = Fixture::new("hook-compact").with_usage_db();
        f.run("prompt", SESSION);

        // Act
        f.run("start", r#"{"session_id":"s1","source":"compact"}"#);

        // Assert
        assert_eq!(f.rows()[0].2, "working");
        assert_eq!(f.endpoint.requests().len(), 2);
    }

    /// What Codex passes to its notify program as the last argument.
    const CODEX_NOTIFY: &str = r#"{"type":"agent-turn-complete","thread-id":"t1","turn-id":"u1","cwd":"/work","input-messages":["hi"],"last-assistant-message":"done"}"#;

    #[test]
    fn codex_notify_json_in_the_last_argument_names_the_session() {
        // Arrange
        let f = Fixture::new("hook-codex-arg").with_usage_db();

        // Act
        f.run_with_args("turn", &[CODEX_NOTIFY], "", false);

        // Assert
        let beats = f.endpoint.requests();
        assert_eq!(beats.len(), 1);
        assert!(
            beats[0].ends_with(r#"{"harness":"codex","session_id":"t1","event":"turn"}"#),
            "{}",
            beats[0]
        );
        assert_eq!(
            f.rows(),
            [("t1".into(), "codex".into(), "waiting".into(), NOW)]
        );
    }

    #[test]
    fn only_the_last_argument_is_read_and_it_wins_over_stdin() {
        // Arrange
        let f = Fixture::new("hook-last-arg").with_usage_db();

        // Act
        f.run_with_args(
            "turn",
            &[r#"{"thread-id":"first"}"#, CODEX_NOTIFY],
            SESSION,
            false,
        );

        // Assert
        let sessions: Vec<String> = f.rows().into_iter().map(|row| row.0).collect();
        assert_eq!(sessions, ["t1"]);
    }

    #[test]
    fn a_last_argument_that_is_not_notify_json_leaves_the_session_to_stdin() {
        // Arrange
        let f = Fixture::new("hook-arg-not-json").with_usage_db();

        // Act
        f.run_with_args("start", &["--verbose"], SESSION, false);

        // Assert
        let sessions: Vec<String> = f.rows().into_iter().map(|row| row.0).collect();
        assert_eq!(sessions, ["s1"]);
    }

    #[test]
    fn malformed_stdin_still_beats_but_writes_no_row() {
        // Arrange
        let f = Fixture::new("hook-malformed").with_usage_db();

        // Act
        f.run("stop", "this is not json");

        // Assert
        let beats = f.endpoint.requests();
        assert_eq!(beats.len(), 1);
        assert!(
            beats[0].ends_with(r#"{"harness":"claude-code","event":"stop"}"#),
            "{}",
            beats[0]
        );
        assert!(f.rows().is_empty());
    }

    #[test]
    fn an_unreachable_collector_does_not_stop_the_state_from_being_recorded() {
        // Arrange
        let f = Fixture::new("hook-unreachable").with_usage_db();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let state = State {
            pid: 1,
            port,
            token: "tok".into(),
            ..State::default()
        };
        std::fs::write(state_path(&f.paths), serde_json::to_string(&state).unwrap()).unwrap();

        // Act
        f.run("waiting", SESSION);

        // Assert
        assert!(f.endpoint.requests().is_empty());
        assert_eq!(f.rows().len(), 1);
    }

    #[test]
    fn a_probe_run_does_nothing() {
        // Arrange
        let f = Fixture::new("hook-probe").with_usage_db();

        // Act
        f.run_with("start", SESSION, true);

        // Assert
        assert_eq!(f.starter.starts(), 0);
        assert!(f.endpoint.requests().is_empty());
        assert!(f.rows().is_empty());
    }

    #[test]
    fn an_event_the_hook_does_not_know_does_nothing() {
        // Arrange
        let f = Fixture::new("hook-unknown").with_usage_db();

        // Act
        f.run("bogus", SESSION);

        // Assert
        assert_eq!(f.starter.starts(), 0);
        assert!(f.endpoint.requests().is_empty());
        assert!(f.rows().is_empty());
    }

    #[test]
    fn without_a_database_the_state_is_skipped_and_no_file_is_made() {
        // Arrange
        let f = Fixture::new("hook-no-db");

        // Act
        f.run("start", SESSION);

        // Assert
        assert_eq!(f.starter.starts(), 1);
        assert!(!f.paths.db.exists());
    }

    #[test]
    fn a_collector_that_has_exited_gets_no_heartbeat() {
        // Arrange
        let f = Fixture::new("hook-exited").with_usage_db();
        let state = State {
            pid: 0,
            port: f.endpoint.port,
            token: "tok".into(),
            ..State::default()
        };
        std::fs::write(state_path(&f.paths), serde_json::to_string(&state).unwrap()).unwrap();

        // Act
        f.run("start", SESSION);

        // Assert
        assert!(f.endpoint.requests().is_empty());
        assert_eq!(f.rows().len(), 1);
    }

    #[test]
    fn a_locked_database_costs_the_hook_well_under_the_normal_busy_wait() {
        // Arrange
        const LIMIT: Duration = Duration::from_secs(2);
        let f = Fixture::new("hook-locked").with_usage_db();
        let holder = Connection::open(&f.paths.db).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = std::time::Instant::now();

        // Act
        f.run("start", SESSION);

        // Assert
        assert!(started.elapsed() < LIMIT, "{:?}", started.elapsed());
        holder.execute_batch("ROLLBACK").unwrap();
        assert!(f.rows().is_empty());
    }
}
