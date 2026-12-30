// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Insights: short tips on how to spend less, written for each active session
//! about once an hour by a small model. aetop measures the findings and the
//! money itself. The model only picks findings and puts them in words. The
//! user turns it off with `insights.enabled`.

mod findings;
mod store;
mod writer;

pub(crate) use findings::{large_saving, pause_saving, LARGE_CONTEXT};
pub use store::read;

use crate::conversation::read_marked;
use crate::run::Paths;
use crate::tui::session_details::Activity;
use crate::util::command::{CommandRunner, ProcessRunner};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use writer::Writer;

const HOUR: i64 = 3_600;
/// The least time between two runs for one session.
const EVERY: i64 = HOUR;
/// How recent the newest message of a session must be. Longer than [`EVERY`],
/// so a session that stopped gets the tips on its last messages too.
const RECENT: i64 = 2 * HOUR;
/// A shorter session has too little to say something about.
const MIN_MESSAGES: i64 = 20;
/// How often the store is asked for sessions that are due.
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// One tip, with the money aetop measured for its finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tip {
    pub title: String,
    pub text: String,
    pub usd: f64,
    /// `usd` is what the tip can save, not what its prompts cost.
    pub saves: bool,
}

/// The tips of one session.
#[derive(Debug, Clone, PartialEq)]
pub struct Insights {
    /// When they were written.
    pub at: i64,
    /// The name of the model that wrote them.
    pub by: String,
    pub tips: Vec<Tip>,
}

/// Writes the tips of every session that is due.
fn update<R: CommandRunner>(
    paths: &Paths,
    runner: &R,
    search: &OsStr,
    now: impl Fn() -> i64,
) -> Result<(), String> {
    // The tips quote the prompts, so without a history they are not kept.
    if !crate::config::insights_enabled(&paths.home)
        || crate::config::history_days(&paths.home) == 0
    {
        return Ok(());
    }
    let writers = Writer::all(paths, search);
    if writers.is_empty() {
        return Ok(());
    }
    for (id, last) in store::due(paths, now())? {
        store::tried(paths, &id, last, now())?;
        let conn = crate::db::open_read_only(&paths.db, store::READ_WAIT)?;
        let events = crate::db::load_usage_events_of_sessions(&conn, std::slice::from_ref(&id))?;
        drop(conn);
        let Ok(marked) = read_marked(paths, &id) else {
            continue;
        };
        let Some(found) = findings::of(&events, &Activity::of(&marked)) else {
            continue;
        };
        let (answer, by) = writer::ask_first(&writers, runner, &found.packet.to_string())?;
        let insights = Insights {
            at: now(),
            by,
            tips: found.tips(answer),
        };
        store::save(paths, &id, &insights)?;
    }
    Ok(())
}

/// Runs [`update`] once a minute on a thread of its own, one at a time, for a
/// loop that must not wait on it.
#[derive(Default)]
pub struct Keeper {
    running: Option<JoinHandle<()>>,
    last: Option<Instant>,
}

impl Keeper {
    pub fn tick(&mut self, paths: &Paths) {
        if self.running.as_ref().is_some_and(|r| !r.is_finished())
            || self.last.is_some_and(|last| last.elapsed() < LOOK_EVERY)
        {
            return;
        }
        self.last = Some(Instant::now());
        let paths = paths.clone();
        self.running = Some(std::thread::spawn(move || {
            let search = std::env::var_os("PATH").unwrap_or_default();
            let now = crate::util::time::now_secs;
            if let Err(why) = update(&paths, &ProcessRunner, &search, now) {
                crate::say::notice_once(&format!("The insights were not written: {why}"));
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::command::{CommandSpec, FakeRunner, Output, RunError};
    use crate::UsageEvent;
    use std::path::PathBuf;

    const NOW: i64 = 1_788_400_000;

    struct Machine {
        paths: Paths,
        bin: PathBuf,
    }

    impl Machine {
        /// A machine with `programs` on its search path and one session with
        /// `messages`, the newest at [`NOW`].
        fn with(name: &str, programs: &[&str], messages: i64) -> Machine {
            let paths = crate::util::scratch_paths(name);
            let bin = paths.home.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            for program in programs {
                std::fs::write(bin.join(program), "").unwrap();
            }
            let conn = crate::db::open_db(&paths.db).unwrap();
            for i in 0..messages {
                let event = UsageEvent {
                    event_id: format!("e{i}"),
                    timestamp: NOW - i,
                    session_id: "one".into(),
                    account: "a".into(),
                    agent: "claude-code".into(),
                    model: "claude-opus-5".into(),
                    repo: "alpha".into(),
                    cache_read_tokens: 400_000,
                    cost_usd: 1.0,
                    ..UsageEvent::default()
                };
                crate::db::upsert_usage_event(&conn, &event).unwrap();
            }
            let project = paths.claude_projects.join("alpha");
            std::fs::create_dir_all(&project).unwrap();
            let line = serde_json::json!({
                "type": "user", "uuid": "u1", "sessionId": "one",
                "timestamp": crate::util::time::iso_utc(NOW - messages),
                "message": {"role": "user", "content": "do it all"},
            });
            std::fs::write(project.join("one.jsonl"), format!("{line}\n")).unwrap();
            Machine { paths, bin }
        }

        fn update(&self, runner: &std::sync::Arc<FakeRunner>, now: i64) -> Result<(), String> {
            update(&self.paths, runner, self.bin.as_os_str(), || now)
        }
    }

    fn claude_says(tips: &serde_json::Value) -> std::sync::Arc<FakeRunner> {
        let said = serde_json::json!({"structured_output": {"tips": tips}});
        FakeRunner::printing(&said.to_string())
    }

    fn one_tip() -> serde_json::Value {
        serde_json::json!([{
            "finding": "large_context", "prompts": [],
            "title": "Compact sooner", "text": "Most messages were large.",
        }])
    }

    #[test]
    fn an_active_session_gets_tips_once_an_hour_while_it_goes_on() {
        // Arrange
        let m = Machine::with("insights-hourly", &["claude"], MIN_MESSAGES);
        let runner = claude_says(&one_tip());

        // Act
        m.update(&runner, NOW).unwrap();
        let first = read(&m.paths, "one").unwrap();
        m.update(&runner, NOW + EVERY - 1).unwrap();
        let soon = runner.calls().len();
        m.update(&runner, NOW + EVERY).unwrap();
        let without_news = runner.calls().len();
        let conn = crate::db::open_db(&m.paths.db).unwrap();
        let newer = UsageEvent {
            event_id: "new".into(),
            timestamp: NOW + 60,
            session_id: "one".into(),
            account: "a".into(),
            ..UsageEvent::default()
        };
        crate::db::upsert_usage_event(&conn, &newer).unwrap();
        m.update(&runner, NOW + EVERY).unwrap();

        // Assert
        assert_eq!((soon, without_news, runner.calls().len()), (1, 1, 2));
        assert_eq!((first.at, first.by.as_str()), (NOW, "Haiku"));
        assert_eq!(first.tips[0].title, "Compact sooner");
        assert!(first.tips[0].saves && first.tips[0].usd > 0.0);
    }

    #[test]
    fn nothing_is_sent_when_it_is_off_without_history_or_with_nothing_to_say() {
        let off = |key: &str, value: serde_json::Value| {
            let m = Machine::with(&format!("insights-{key}"), &["claude"], MIN_MESSAGES);
            crate::config::save_app(&m.paths.home, key, &value).unwrap();
            m
        };
        let machines = [
            off("insights.enabled", false.into()),
            off("history.days", 0.into()),
            Machine::with("insights-short", &["claude"], MIN_MESSAGES - 1),
            Machine::with("insights-no-agent", &[], MIN_MESSAGES),
        ];
        for m in machines {
            let runner = claude_says(&one_tip());
            m.update(&runner, NOW).unwrap();
            assert!(runner.calls().is_empty(), "{:?}", m.paths.home);
        }

        let old = Machine::with("insights-old", &["claude"], MIN_MESSAGES);
        let runner = claude_says(&one_tip());
        old.update(&runner, NOW + RECENT + 1).unwrap();
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_failed_run_waits_an_hour_and_keeps_the_last_tips() {
        let m = Machine::with("insights-failed", &["claude"], MIN_MESSAGES);
        let broken = FakeRunner::answering(Err(RunError::NotFound));

        let failed = m.update(&broken, NOW);
        m.update(&broken, NOW + 60).unwrap();

        assert!(failed.is_err());
        assert_eq!(broken.calls().len(), 1);
        assert_eq!(read(&m.paths, "one"), None);
    }

    /// Answers for `claude` and `codex`, or fails for one that is not set.
    struct Agents {
        calls: std::sync::Mutex<Vec<CommandSpec>>,
        claude: bool,
        lean_codex: bool,
    }

    impl CommandRunner for Agents {
        fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
            self.calls.lock().unwrap().push(spec.clone());
            let lean = spec.args.iter().any(|a| a == "--no-subagents");
            let tips = serde_json::json!({"tips": one_tip()});
            let (answers, stdout) = if spec.program.ends_with("claude") {
                (self.claude, serde_json::json!({"structured_output": tips}))
            } else {
                let item = serde_json::json!({"type": "agent_message", "text": tips.to_string()});
                (self.lean_codex || !lean, serde_json::json!({"item": item}))
            };
            let failed = r#"{"is_error":true,"result":"Not logged in"}"#;
            Ok(Output {
                success: answers,
                stdout: if answers {
                    stdout.to_string()
                } else {
                    failed.into()
                },
            })
        }
    }

    /// Who wrote the tips and what each call read, on a machine with
    /// `programs` of which some answer.
    fn written_by(programs: &[&str], claude: bool, lean_codex: bool) -> (String, Vec<String>) {
        let name = format!("insights-{}-{claude}-{lean_codex}", programs.join("-"));
        let m = Machine::with(&name, programs, MIN_MESSAGES);
        let agents = Agents {
            calls: Default::default(),
            claude,
            lean_codex,
        };
        let done = update(&m.paths, &agents, m.bin.as_os_str(), || NOW);
        let by = match done {
            Ok(()) => read(&m.paths, "one").unwrap().by,
            Err(why) => why,
        };
        let calls = agents.calls.into_inner().unwrap();
        (by, calls.into_iter().filter_map(|c| c.input).collect())
    }

    #[test]
    fn the_cheapest_agent_that_answers_writes_the_tips() {
        let both = &["codex", "claude"][..];

        for (programs, claude, lean_codex, by, calls) in [
            (both, true, true, "GPT Luna", 1),
            (both, true, false, "Haiku", 2),
            (both, false, false, "GPT Luna", 3),
            (&["codex"][..], true, true, "GPT Luna", 1),
            (&["claude"][..], true, true, "Haiku", 1),
        ] {
            let (wrote, inputs) = written_by(programs, claude, lean_codex);
            assert_eq!((wrote.as_str(), inputs.len()), (by, calls), "{programs:?}");
        }
        let (why, _) = written_by(&["claude"], false, false);
        assert!(why.contains("Not logged in"), "{why}");
    }

    #[test]
    fn the_name_says_when_codex_was_at_its_limit() {
        /// `codex` at its usage limit, and a `claude` that answers.
        struct CodexAtLimit;

        impl CommandRunner for CodexAtLimit {
            fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
                let claude = spec.program.ends_with("claude");
                let said = if claude {
                    serde_json::json!({"structured_output": {"tips": one_tip()}})
                } else {
                    let why = "You\u{2019}ve hit your usage limit. Try again at 1:14 PM.";
                    serde_json::json!({"type": "turn.failed", "error": {"message": why}})
                };
                Ok(Output {
                    success: claude,
                    stdout: said.to_string(),
                })
            }
        }
        // Arrange
        let m = Machine::with("insights-limit", &["codex", "claude"], MIN_MESSAGES);

        // Act
        update(&m.paths, &CodexAtLimit, m.bin.as_os_str(), || NOW).unwrap();

        // Assert
        let by = read(&m.paths, "one").unwrap().by;
        assert_eq!(by, "Haiku (Codex limit reached)");
    }

    #[test]
    fn only_the_plain_codex_call_gets_the_instructions_as_input() {
        let (_, inputs) = written_by(&["codex"], false, false);

        assert!(inputs[0].starts_with('{'), "{}", inputs[0]);
        assert!(inputs[1].starts_with("You review"), "{}", inputs[1]);
    }

    #[test]
    fn the_prompts_go_through_the_input_and_never_on_the_command_line() {
        let m = Machine::with("insights-input", &["claude"], MIN_MESSAGES);
        let runner = claude_says(&one_tip());

        m.update(&runner, NOW).unwrap();

        let call = &runner.calls()[0];
        assert!(call.args.iter().all(|a| !a.contains("do it all")));
        assert!(call.input.as_ref().unwrap().contains("do it all"));
    }

    #[test]
    fn the_tips_go_with_the_history() {
        let m = Machine::with("insights-pruned", &["claude"], MIN_MESSAGES);
        m.update(&claude_says(&one_tip()), NOW).unwrap();

        crate::history::update(&m.paths, 30, NOW + 1).unwrap();
        let kept = read(&m.paths, "one").is_some();
        crate::history::update(&m.paths, 0, NOW + 2).unwrap();

        assert!(kept && read(&m.paths, "one").is_none());
    }
}
