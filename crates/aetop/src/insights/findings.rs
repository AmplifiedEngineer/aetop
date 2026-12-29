// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What aetop measures in a session before the model sees it: each finding
//! with its cost, and the prompts it can name. The model gets shares of the
//! cost and no output of a tool.

use super::writer::Said;
use super::Tip;
use crate::tui::fmt::fit;
use crate::tui::session_details::{
    one_line, parts_of, prompt_tokens, rebuilds, Activity, Rebuild, SessionDetails,
};
use crate::UsageEvent;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};

/// The context above this size counts as avoidable: a summary fits well under.
pub(crate) const LARGE_CONTEXT: u64 = 200_000;
/// About what a new session writes to the cache before its first prompt.
const FRESH_CONTEXT: f64 = 30_000.0;
/// The share of failed tool calls that is worth a word.
const FAILED_SHARE: f64 = 0.05;
/// The prompts the model sees: the dearest and the newest.
const DEAREST: usize = 12;
const NEWEST: usize = 12;
const PROMPT_TEXT: usize = 200;
const MAX_TIPS: usize = 4;
const TITLE_TEXT: usize = 60;
const TIP_TEXT: usize = 240;

const COLD_CACHE: &str = "cold_cache";
const LARGE: &str = "large_context";
const FAILED: &str = "failed_calls";
const COSTLY: &str = "costly_prompts";

pub(super) struct Findings {
    /// What the model gets.
    pub packet: Value,
    /// What each finding can save.
    savings: BTreeMap<&'static str, f64>,
    /// The cost of each prompt in `packet`, by its id.
    costs: BTreeMap<String, f64>,
}

struct Request {
    id: String,
    text: String,
    cost_usd: f64,
    messages: usize,
    context: u64,
}

/// What a new session after each long pause would have saved.
pub(crate) fn pause_saving(lost: &[Rebuild]) -> f64 {
    let saved = |context: u64| (1.0 - FRESH_CONTEXT / context.max(1) as f64).max(0.0);
    lost.iter().map(|r| r.cost_usd * saved(r.context)).sum()
}

/// What rereading the context above [`LARGE_CONTEXT`] cost.
pub(crate) fn large_saving(ordered: &[&UsageEvent]) -> f64 {
    let above = |e: &UsageEvent| 1.0 - LARGE_CONTEXT as f64 / prompt_tokens(e) as f64;
    let large = ordered.iter().filter(|e| prompt_tokens(e) > LARGE_CONTEXT);
    large.map(|e| parts_of(e).cache_read * above(e)).sum()
}

fn requests(ordered: &[&UsageEvent], activity: &Activity) -> Vec<Request> {
    let from = |at: i64| ordered.partition_point(|e| e.timestamp < at);
    let prompts = &activity.prompts;
    let all = prompts.iter().enumerate().map(|(i, p)| {
        let next = prompts.get(i + 1);
        let end = next.map_or(ordered.len(), |next| from(next.at));
        let answers = &ordered[from(p.at).min(end)..end];
        Request {
            id: format!("p{}", i + 1),
            text: fit(&without_secrets(&p.text), PROMPT_TEXT),
            cost_usd: answers.iter().map(|e| e.cost_usd).sum(),
            messages: answers.len(),
            context: answers.iter().map(|e| prompt_tokens(e)).max().unwrap_or(0),
        }
    });
    all.filter(|r| r.messages > 0).collect()
}

/// The findings of a session, `None` when it cost nothing or has no prompt.
pub(super) fn of(events: &[UsageEvent], activity: &Activity) -> Option<Findings> {
    let d = SessionDetails::of(events)?;
    let mut ordered: Vec<&UsageEvent> = events.iter().collect();
    ordered.sort_by_key(|e| e.timestamp);
    let requests = requests(&ordered, activity);
    if d.cost_usd <= 0.0 || requests.is_empty() {
        return None;
    }
    let percent = |usd: f64| (100.0 * usd / d.cost_usd).round();
    let mut found = Map::new();
    let mut savings = BTreeMap::new();

    let mut lost = rebuilds(&ordered);
    if !lost.is_empty() {
        let saving = pause_saving(&lost);
        lost.sort_by_key(|r| r.context);
        let longest = lost.iter().map(|r| r.pause).max().unwrap_or(0);
        found.insert(
            COLD_CACHE.into(),
            json!({
                "what": "after a pause of an hour or more the agent wrote the whole context to the cache again",
                "times": lost.len(),
                "longest_pause_hours": (longest as f64 / 360.0).round() / 10.0,
                "typical_context_tokens": lost[lost.len() / 2].context,
                "saving_percent": percent(saving),
            }),
        );
        savings.insert(COLD_CACHE, saving);
    }

    let large: Vec<_> = ordered
        .iter()
        .filter(|e| prompt_tokens(e) > LARGE_CONTEXT)
        .collect();
    if !large.is_empty() {
        let saving = large_saving(&ordered);
        found.insert(
            LARGE.into(),
            json!({
                "what": "messages sent while the context was over 200000 tokens; the saving is what rereading the part above that cost",
                "messages_over_200k": large.len(),
                "share_of_messages_percent": 100 * large.len() / ordered.len(),
                "saving_percent": percent(saving),
            }),
        );
        savings.insert(LARGE, saving);
    }

    let calls = activity.calls();
    if let Some(failed) = activity.failed {
        if failed as f64 > calls as f64 * FAILED_SHARE {
            found.insert(
                FAILED.into(),
                json!({"what": "tool calls that returned an error", "failed": failed, "calls": calls}),
            );
        }
    }
    found.insert(
        COSTLY.into(),
        json!({"what": "requests whose own text made the work longer; you pick them from the prompts"}),
    );

    let shown = shown(&requests);
    let prompts: Vec<Value> = shown
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "text": r.text,
                "messages": r.messages,
                "context_tokens": r.context,
                "cost_percent": percent(r.cost_usd),
            })
        })
        .collect();
    let packet = json!({
        "session": {
            "project": d.repo,
            "hours": (d.last - d.first) / 3_600,
            "prompts": requests.len(),
            "messages": d.messages,
            "cost_percent": {
                "answers": percent(d.paid.output),
                "cache_writes": percent(d.paid.cache_write),
                "rereading": percent(d.paid.cache_read),
            },
            "context_tokens_now": d.context_tokens,
            "compactions": activity.compactions.len(),
        },
        "findings": found,
        "prompts": prompts,
    });
    Some(Findings {
        packet,
        savings,
        costs: shown.iter().map(|r| (r.id.clone(), r.cost_usd)).collect(),
    })
}

/// The dearest and the newest requests, oldest first.
fn shown(requests: &[Request]) -> Vec<&Request> {
    let mut by_cost: Vec<usize> = (0..requests.len()).collect();
    by_cost.sort_by(|a, b| requests[*b].cost_usd.total_cmp(&requests[*a].cost_usd));
    let newest = requests.len().saturating_sub(NEWEST)..requests.len();
    let mut kept: Vec<usize> = by_cost.into_iter().take(DEAREST).chain(newest).collect();
    kept.sort_unstable();
    kept.dedup();
    kept.into_iter().map(|i| &requests[i]).collect()
}

impl Findings {
    /// The tips to show: those on a finding that was sent, each with the money
    /// measured for it.
    pub(super) fn tips(&self, said: Vec<Said>) -> Vec<Tip> {
        let mut used = HashSet::new();
        let tips = said.into_iter().filter_map(|s| {
            self.packet["findings"].get(&s.finding)?;
            let costly = s.finding == COSTLY;
            let named: HashSet<&String> = s.prompts.iter().collect();
            let costs = named.iter().filter_map(|id| self.costs.get(*id));
            let (usd, saves) = match self.savings.get(s.finding.as_str()) {
                Some(saving) => (*saving, true),
                None if costly => (costs.sum(), false),
                None => (0.0, false),
            };
            let title = fit(&plain(&s.title), TITLE_TEXT);
            let text = fit(&plain(&s.text), TIP_TEXT);
            let nothing = title.is_empty() || (costly && usd <= 0.0);
            // Only the prompts give more than one tip.
            if nothing || (!costly && !used.insert(s.finding)) {
                return None;
            }
            Some(Tip {
                title,
                text,
                usd,
                saves,
            })
        });
        tips.take(MAX_TIPS).collect()
    }
}

/// `text` on one line, with the quotes a keyboard has.
fn plain(text: &str) -> String {
    one_line(text)
        .replace(['\u{201c}', '\u{201d}'], "\"")
        .replace(['\u{2018}', '\u{2019}'], "'")
}

const SECRET: &str = "[secret]";
/// How the tokens of common services start.
const TOKEN_STARTS: [&str; 10] = [
    "sk-",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "glpat-",
    "xox",
    "AKIA",
    "eyJ",
];
const SECRET_NAMES: [&str; 6] = ["password", "passwd", "secret", "token", "api_key", "apikey"];
/// A run of letters and digits this long is a key more often than a word.
const KEY_LENGTH: usize = 32;

/// `text` with what looks like a password, a token or a key taken out.
fn without_secrets(text: &str) -> String {
    let mut after_name = false;
    let words = text.split_whitespace().map(|word| {
        let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let lower = word.to_lowercase();
        let named = |end: char| {
            let (name, value) = lower.split_once(end)?;
            let name = name.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            SECRET_NAMES
                .iter()
                .any(|n| name.ends_with(n))
                .then_some(value.is_empty())
        };
        let field = named('=').or_else(|| named(':'));
        let key = bare.len() >= KEY_LENGTH
            && bare.chars().any(|c| c.is_ascii_digit())
            && bare
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_+=".contains(c));
        let secret = std::mem::take(&mut after_name)
            || TOKEN_STARTS.iter().any(|start| bare.starts_with(start))
            || field == Some(false)
            || key;
        after_name = field == Some(true) || lower == "bearer";
        if secret {
            SECRET
        } else {
            word
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::session_details::Prompt;

    const NOW: i64 = 1_788_400_000;
    const HOUR: i64 = 3_600;

    fn event(at: i64, written: u64, read: u64) -> UsageEvent {
        UsageEvent {
            event_id: at.to_string(),
            timestamp: at,
            model: "claude-opus-5".into(),
            repo: "alpha".into(),
            cache_creation_tokens: written,
            cache_read_tokens: read,
            cost_usd: 1.0,
            ..UsageEvent::default()
        }
    }

    fn prompt(at: i64, text: &str) -> Prompt {
        Prompt {
            at,
            text: text.into(),
        }
    }

    fn said(finding: &str, prompts: &[&str]) -> Said {
        Said {
            finding: finding.into(),
            prompts: prompts.iter().map(ToString::to_string).collect(),
            title: "Do\nthis".into(),
            text: "\u{201c}It\u{2019}s\u{201d} better".into(),
        }
    }

    fn found() -> Findings {
        let events = [
            event(NOW, 60_000, 0),
            event(NOW + 2 * HOUR, 60_000, 0),
            event(NOW + 2 * HOUR + 1, 0, 400_000),
        ];
        let activity = Activity {
            prompts: vec![prompt(NOW - 1, "start"), prompt(NOW + HOUR, "go on")],
            tools: vec![("Bash".into(), 10)],
            failed: Some(5),
            ..Activity::default()
        };
        of(&events, &activity).unwrap()
    }

    #[test]
    fn each_finding_carries_the_saving_that_was_measured() {
        let f = found();

        // Half of a 60K rebuild is above a fresh context, and half of a
        // 400K reread is above the limit.
        assert!(
            (f.savings[COLD_CACHE] - 0.5).abs() < 1e-9,
            "{:?}",
            f.savings
        );
        assert!((f.savings[LARGE] - 0.5).abs() < 1e-9, "{:?}", f.savings);
        assert_eq!(f.packet["findings"][COLD_CACHE]["longest_pause_hours"], 2.0);
        assert_eq!(f.packet["findings"][FAILED]["failed"], 5);
        assert_eq!(
            f.costs,
            BTreeMap::from([("p1".into(), 1.0), ("p2".into(), 2.0)])
        );
        assert!(!f.packet.to_string().contains("usd"), "shares only");
    }

    #[test]
    fn only_tips_on_a_known_finding_are_kept_and_each_finding_once() {
        let tips = found().tips(vec![
            said(LARGE, &[]),
            said(LARGE, &[]),
            said("made_up", &[]),
            said(COSTLY, &["p9"]),
            said(COSTLY, &["p2", "p2"]),
            said(FAILED, &[]),
            said(COLD_CACHE, &[]),
            said(COSTLY, &["p1"]),
        ]);

        let money: Vec<(f64, bool)> = tips
            .iter()
            .map(|t| ((t.usd * 100.0).round() / 100.0, t.saves))
            .collect();
        assert_eq!(
            money,
            [(0.5, true), (2.0, false), (0.0, false), (0.5, true)]
        );
        assert_eq!(tips[0].title, "Do this");
        assert_eq!(tips[0].text, "\"It's\" better");
    }

    #[test]
    fn a_session_without_a_cost_or_a_prompt_has_nothing_to_send() {
        let free = UsageEvent {
            cost_usd: 0.0,
            ..event(NOW, 10, 10)
        };
        let activity = Activity {
            prompts: vec![prompt(NOW, "hi")],
            ..Activity::default()
        };

        assert!(of(&[], &activity).is_none());
        assert!(of(&[free], &activity).is_none());
        assert!(of(&[event(NOW, 10, 10)], &Activity::default()).is_none());
    }

    #[test]
    fn the_model_sees_the_dearest_and_the_newest_prompts() {
        let count = 60;
        let events: Vec<UsageEvent> = (0..count)
            .map(|i| UsageEvent {
                cost_usd: (count - i) as f64,
                ..event(NOW + i, 10, 10)
            })
            .collect();
        let activity = Activity {
            prompts: (0..count).map(|i| prompt(NOW + i, "x")).collect(),
            ..Activity::default()
        };

        let f = of(&events, &activity).unwrap();

        assert_eq!(f.costs.len(), DEAREST + NEWEST);
        assert!(f.costs.contains_key("p1") && f.costs.contains_key("p60"));
        assert!(!f.costs.contains_key("p30"));
    }

    #[test]
    fn what_looks_like_a_secret_is_taken_out() {
        for (text, want) in [
            ("use sk-ant-abc123 now", "use [secret] now"),
            ("set API_KEY=hunter2 please", "set [secret] please"),
            ("password: hunter2", "password: [secret]"),
            (
                "Authorization: Bearer abc",
                "Authorization: Bearer [secret]",
            ),
            ("key 0123456789abcdef0123456789abcdef", "key [secret]"),
            ("stop using the Claude token", "stop using the Claude token"),
            ("fix the token: count", "fix the token: [secret]"),
            ("Do it all.", "Do it all."),
        ] {
            assert_eq!(without_secrets(text), want);
        }
    }
}
