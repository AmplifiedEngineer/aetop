// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What the kept conversations say across sessions: the costliest prompts and
//! sessions, the tools that fail, and what long pauses and large contexts
//! cost. It reads this machine's files only and asks no model.

use crate::conversation::{Conversation, Entry, Speaker};
use crate::insights::{large_saving, pause_saving, LARGE_CONTEXT};
use crate::run::Paths;
use crate::tui::session_details::{prompt_tokens, prompts_of, rebuilds};
use crate::util::store::Connection;
use crate::UsageEvent;
use std::collections::{BTreeMap, HashMap};

/// The rows kept of each list.
const MAX_ROWS: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct TopPrompt {
    pub session: String,
    pub repo: String,
    pub at: i64,
    pub text: String,
    /// What the messages from this prompt to the next one cost.
    pub cost_usd: f64,
    pub messages: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TopSession {
    pub id: String,
    pub repo: String,
    pub last: i64,
    pub cost_usd: f64,
    /// The part of the cost that pauses and a large context added.
    pub avoidable_usd: f64,
    /// The title of its tip that saves most, when it has one.
    pub tip: Option<String>,
}

/// One reason a session cost more than it had to.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cause {
    pub usd: f64,
    /// The messages it happened to.
    pub times: usize,
    pub sessions: usize,
}

impl Cause {
    fn add(&mut self, usd: f64, times: usize) {
        if times > 0 {
            self.usd += usd;
            self.times += times;
            self.sessions += 1;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolFailures {
    pub tool: String,
    pub calls: usize,
    pub failed: usize,
    /// The most failures in a row in one session.
    pub in_a_row: usize,
    /// The sessions with a failure.
    pub sessions: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overview {
    /// False when `history.days` is 0, so there are no prompts and no tools.
    pub keeps_history: bool,
    pub cost_usd: f64,
    pub pauses: Cause,
    pub large_context: Cause,
    /// The costliest first, like `sessions`.
    pub prompts: Vec<TopPrompt>,
    pub sessions: Vec<TopSession>,
    /// The tools with a failure, the most failures first.
    pub tools: Vec<ToolFailures>,
}

impl Overview {
    pub fn avoidable_usd(&self) -> f64 {
        self.pauses.usd + self.large_context.usd
    }
}

/// Reads the overview of `events`, the usage of this machine in the range.
pub fn read(paths: &Paths, events: &[UsageEvent]) -> Result<Overview, String> {
    let mut by_session: HashMap<&str, Vec<&UsageEvent>> = HashMap::new();
    for e in events.iter().filter(|e| !e.session_id.is_empty()) {
        by_session.entry(&e.session_id).or_default().push(e);
    }
    let mut out = Overview {
        keeps_history: crate::config::history_days(&paths.home) > 0,
        ..Overview::default()
    };
    let db = crate::history::path(paths);
    let history = (out.keeps_history && db.exists())
        .then(|| crate::history::open_read_only(&db))
        .transpose()?;
    let mut said = match &history {
        Some(conn) => prompts(conn)?,
        None => HashMap::new(),
    };
    for (id, mut ordered) in by_session {
        ordered.sort_by_key(|e| e.timestamp);
        out.add_session(id, &ordered, said.remove(id));
    }
    out.prompts
        .sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    out.prompts.truncate(MAX_ROWS);
    out.sessions
        .sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    out.sessions.truncate(MAX_ROWS);
    for session in &mut out.sessions {
        let insights = crate::insights::read(paths, &session.id);
        let tips = insights.map(|i| i.tips).unwrap_or_default();
        let best = tips.into_iter().filter(|t| t.saves);
        session.tip = best.max_by(|a, b| a.usd.total_cmp(&b.usd)).map(|t| t.title);
    }
    if let Some(conn) = &history {
        out.tools = tools(conn, events)?;
    }
    Ok(out)
}

impl Overview {
    fn add_session(&mut self, id: &str, ordered: &[&UsageEvent], said: Option<Conversation>) {
        let Some(newest) = ordered.last() else {
            return;
        };
        let cost_usd = ordered.iter().map(|e| e.cost_usd).sum();
        let lost = rebuilds(ordered);
        let is_large = |e: &&&UsageEvent| prompt_tokens(e) > LARGE_CONTEXT;
        let (pauses, large) = (pause_saving(&lost), large_saving(ordered));
        self.cost_usd += cost_usd;
        self.pauses.add(pauses, lost.len());
        self.large_context
            .add(large, ordered.iter().filter(is_large).count());
        self.sessions.push(TopSession {
            id: id.to_string(),
            repo: newest.repo.clone(),
            last: newest.timestamp,
            cost_usd,
            avoidable_usd: pauses + large,
            tip: None,
        });
        let Some(said) = said else {
            return;
        };
        let from = |at: i64| ordered.partition_point(|e| e.timestamp < at);
        let prompts = prompts_of(&said);
        for (i, prompt) in prompts.iter().enumerate() {
            let end = prompts
                .get(i + 1)
                .map_or(ordered.len(), |next| from(next.at));
            let answers = &ordered[from(prompt.at).min(end)..end];
            if let Some(first) = answers.first() {
                self.prompts.push(TopPrompt {
                    session: id.to_string(),
                    repo: first.repo.clone(),
                    at: prompt.at,
                    text: prompt.text.clone(),
                    cost_usd: answers.iter().map(|e| e.cost_usd).sum(),
                    messages: answers.len(),
                });
            }
        }
    }
}

/// The kept prompts of every session, oldest first.
fn prompts(conn: &Connection) -> Result<HashMap<String, Conversation>, String> {
    let err = |e: crate::util::store::Error| format!("the history could not be read: {e}");
    let mut stmt = conn
        .prepare(
            "SELECT session_id, timestamp, text FROM entries
             WHERE speaker = 'you' ORDER BY timestamp, id",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map([], |r| {
            let entry = Entry {
                at: r.get(1)?,
                speaker: Speaker::You,
                text: r.get(2)?,
                image: None,
            };
            Ok((r.get::<_, String>(0)?, entry))
        })
        .map_err(err)?;
    let mut out: HashMap<String, Conversation> = HashMap::new();
    for row in rows {
        let (session, entry) = row.map_err(err)?;
        let of = out.entry(session).or_insert_with(|| Conversation {
            agent: String::new(),
            entries: Vec::new(),
        });
        of.entries.push(entry);
    }
    Ok(out)
}

/// The tools with a failed call in the sessions and the time of `events`.
fn tools(conn: &Connection, events: &[UsageEvent]) -> Result<Vec<ToolFailures>, String> {
    let err = |e: crate::util::store::Error| format!("the tool calls could not be read: {e}");
    let mut spans: HashMap<&str, (i64, i64)> = HashMap::new();
    for e in events {
        let span = spans
            .entry(&e.session_id)
            .or_insert((e.timestamp, e.timestamp));
        *span = (span.0.min(e.timestamp), span.1.max(e.timestamp));
    }
    let mut stmt = conn
        .prepare(
            "SELECT session_id, tool, timestamp, failed FROM tool_calls
             ORDER BY session_id, tool, timestamp, id",
        )
        .map_err(err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })
        .map_err(err)?;
    let mut found: BTreeMap<String, ToolFailures> = BTreeMap::new();
    let mut run = Run::default();
    for row in rows {
        let (session, tool, at, failed) = row.map_err(err)?;
        let inside = spans
            .get(session.as_str())
            .is_some_and(|(first, last)| (*first..=*last).contains(&at));
        if !inside {
            continue;
        }
        let of = found.entry(tool.clone()).or_insert_with(|| ToolFailures {
            tool: tool.clone(),
            calls: 0,
            failed: 0,
            in_a_row: 0,
            sessions: 0,
        });
        if (run.session.as_str(), run.tool.as_str()) != (session.as_str(), tool.as_str()) {
            run = Run {
                session,
                tool,
                ..Run::default()
            };
        }
        of.calls += 1;
        if failed {
            of.failed += 1;
            of.sessions += usize::from(!run.failed_before);
            run.failed_before = true;
            run.length += 1;
            of.in_a_row = of.in_a_row.max(run.length);
        } else {
            run.length = 0;
        }
    }
    let mut out: Vec<_> = found.into_values().filter(|t| t.failed > 0).collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.failed));
    out.truncate(MAX_ROWS);
    Ok(out)
}

/// The failures in a row of one tool in one session.
#[derive(Default)]
struct Run {
    session: String,
    tool: String,
    length: usize,
    failed_before: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 2026-09-03T01:00:00Z.
    const NOW: i64 = 1_788_397_200;

    fn event(session: &str, at: i64, cost_usd: f64) -> UsageEvent {
        UsageEvent {
            event_id: format!("{session}{at}"),
            timestamp: at,
            session_id: session.into(),
            model: "claude-opus-5".into(),
            repo: format!("repo-{session}"),
            input_tokens: 10,
            cost_usd,
            ..UsageEvent::default()
        }
    }

    fn time(at: i64) -> String {
        let minute = (at - NOW) / 60;
        format!("2026-09-03T01:{minute:02}:00.000Z")
    }

    fn prompt(at: i64, text: &str) -> String {
        json!({"type": "user", "uuid": format!("u{at}"), "timestamp": time(at),
               "message": {"content": text}})
        .to_string()
    }

    fn call(at: i64, tool: &str, failed: bool) -> String {
        let made = json!({"type": "assistant", "uuid": format!("a{at}"), "timestamp": time(at),
            "message": {"content": [{"type": "tool_use", "id": format!("t{at}"), "name": tool,
                                     "input": {"command": "x"}}]}});
        let done = json!({"type": "user", "uuid": format!("r{at}"), "timestamp": time(at),
            "message": {"content": [{"type": "tool_result", "tool_use_id": format!("t{at}"),
                                     "is_error": failed, "content": "a secret"}]}});
        format!("{made}\n{done}")
    }

    fn home(tag: &str, sessions: &[(&str, Vec<String>)]) -> Paths {
        let paths = Paths::from_home(&crate::util::scratch_dir(tag));
        let project = paths.claude_projects.join("-work");
        std::fs::create_dir_all(&project).unwrap();
        for (id, lines) in sessions {
            let text = lines.join("\n") + "\n";
            std::fs::write(project.join(format!("{id}.jsonl")), text).unwrap();
        }
        paths
    }

    #[test]
    fn prompts_and_sessions_are_listed_by_what_they_cost() {
        // Arrange
        let at = |minute: i64| NOW + minute * 60;
        let paths = home(
            "overview-prompts",
            &[
                (
                    "a",
                    vec![prompt(at(0), "small"), prompt(at(10), "build it all")],
                ),
                ("b", vec![prompt(at(0), "ask")]),
            ],
        );
        crate::history::update(&paths, 30, NOW).unwrap();
        let events = [
            event("a", at(1), 1.0),
            event("a", at(11), 4.0),
            event("a", at(12), 5.0),
            event("b", at(1), 2.0),
        ];
        // Act
        let found = read(&paths, &events).unwrap();
        // Assert
        let prompts: Vec<_> = found
            .prompts
            .iter()
            .map(|p| (p.text.as_str(), p.cost_usd, p.messages, p.session.as_str()))
            .collect();
        assert_eq!(
            prompts,
            [
                ("build it all", 9.0, 2, "a"),
                ("ask", 2.0, 1, "b"),
                ("small", 1.0, 1, "a")
            ]
        );
        let sessions: Vec<_> = found
            .sessions
            .iter()
            .map(|s| (s.id.as_str(), s.cost_usd))
            .collect();
        assert_eq!(sessions, [("a", 10.0), ("b", 2.0)]);
        assert_eq!(found.cost_usd, 12.0);
    }

    #[test]
    fn failures_are_counted_by_tool_with_the_longest_run() {
        // Arrange
        let at = |minute: i64| NOW + minute * 60;
        let lines = |fails: &[bool]| -> Vec<String> {
            let calls = fails.iter().enumerate();
            calls
                .map(|(i, failed)| call(at(i as i64 + 1), "Bash", *failed))
                .collect()
        };
        let mut a = lines(&[true, true, false, true]);
        a.push(call(at(9), "Read", false));
        // Outside the time of the events.
        a.push(call(at(40), "Bash", true));
        let paths = home(
            "overview-tools",
            &[("a", a), ("b", lines(&[true])), ("c", lines(&[false]))],
        );
        crate::history::update(&paths, 30, NOW).unwrap();
        let ids = ["a", "b", "c"];
        let events: Vec<_> = ids
            .iter()
            .flat_map(|id| [event(id, at(0), 1.0), event(id, at(20), 1.0)])
            .collect();
        // Act
        let found = read(&paths, &events).unwrap();
        // Assert
        let bash = ToolFailures {
            tool: "Bash".into(),
            calls: 6,
            failed: 4,
            in_a_row: 2,
            sessions: 2,
        };
        assert_eq!(found.tools, [bash]);
        let kept = std::fs::read(crate::history::path(&paths)).unwrap();
        assert!(!kept.windows(8).any(|w| w == b"a secret"));
    }

    #[test]
    fn a_long_pause_and_a_large_context_are_what_could_be_saved() {
        // Arrange
        let paths = home("overview-saving", &[]);
        let mut large = event("a", NOW, 2.0);
        large.cache_read_tokens = 400_000;
        let mut after_a_break = event("a", NOW + 7_200, 3.0);
        after_a_break.cache_creation_tokens = 300_000;
        // Act
        let found = read(&paths, &[large, after_a_break]).unwrap();
        // Assert
        assert_eq!((found.pauses.times, found.pauses.sessions), (1, 1));
        assert_eq!(found.large_context.times, 2);
        assert!(found.pauses.usd > 0.0 && found.large_context.usd > 0.0);
        assert!(found.avoidable_usd() < found.cost_usd);
        assert_eq!(found.sessions[0].avoidable_usd, found.avoidable_usd());
    }

    #[test]
    fn without_a_history_the_costs_stay_and_the_view_knows_why() {
        let paths = home("overview-off", &[("a", vec![prompt(NOW, "hi")])]);
        crate::config::update(&paths.home, |doc| {
            crate::config::insert(doc, "history.days", serde_json::Value::from(0));
            Ok(())
        })
        .unwrap();

        let found = read(&paths, &[event("a", NOW, 1.0)]).unwrap();

        assert!(!found.keeps_history);
        assert!(found.prompts.is_empty() && found.tools.is_empty());
        assert_eq!(found.sessions.len(), 1);
    }
}
