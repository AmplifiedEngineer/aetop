// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The busy sample month the README pictures are drawn from: two months of
//! working days with three models, hourly activity and a monthly budget. It
//! is fixed arrays and arithmetic only, so every run gives the same events.

use super::data::Data;
use crate::aggregate::Group;
use crate::conversation::{Conversation, Entry, Speaker};
use crate::limits::store::{self, LimitRow};
use crate::limits::LimitPeriod;
use crate::limits_source::Sources;
use crate::overview::{Cause, Overview, ToolFailures, TopPrompt, TopSession};
use crate::query::{month_first_day, AgentView, HealthView};
use crate::telemetry_db::{Health, ToolStat};
use crate::UsageEvent;

const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;
const MINUTE: i64 = 60;
/// Last month runs at this share of this month's level.
const PREVIOUS_MONTH_LEVEL: f64 = 0.8;
/// 1970-01-01 was a Thursday, three days after Monday.
const EPOCH_WEEKDAY_SHIFT: i64 = 3;
const WEEK_DAYS: i64 = 7;
/// Spend in dollars of a whole day, Monday first.
const WEEKDAY_SPEND: [f64; 7] = [26.0, 34.0, 38.0, 31.0, 22.0, 6.0, 4.0];
/// A week-to-week factor so the same weekday differs from week to week,
/// picked by week number.
const DAY_WOBBLE: [f64; 7] = [0.85, 1.1, 0.95, 1.2, 0.9, 1.05, 1.0];
/// The hours of work and how much of the day's spend each one gets.
const WORK_HOURS: [(i64, f64); 9] = [
    (9, 0.08),
    (10, 0.14),
    (11, 0.13),
    (12, 0.05),
    (13, 0.1),
    (14, 0.16),
    (15, 0.14),
    (16, 0.12),
    (17, 0.08),
];
/// Hours of work that share one session.
const HOURS_PER_SESSION: usize = 3;
/// Model id and its share of the spend: an Opus, a Sonnet and a Haiku.
const MODEL_SHARES: [(&str, f64); 3] = [
    ("claude-opus-5-5", 0.62),
    ("claude-sonnet-5-5", 0.30),
    ("claude-haiku-5-5", 0.08),
];
const PROJECTS: [&str; 4] = ["api-gateway", "web-app", "data-pipeline", "docs-site"];
/// Tokens an event carries per dollar it costs.
const INPUT_PER_USD: f64 = 60_000.0;
const OUTPUT_PER_USD: f64 = 8_000.0;
const CACHE_READ_PER_USD: f64 = 600_000.0;
/// Events of the live session, as seconds before now, with their cost.
const LIVE_EVENTS: [(i64, f64); 4] = [(20, 0.9), (300, 0.6), (900, 1.4), (1_800, 0.8)];
/// The monthly budget in dollars, and how much of the 5 hour and 7 day plan
/// windows is used.
const MONTHLY_BUDGET: f64 = 600.0;
const FIVE_HOUR_USED: f64 = 38.0;
const SEVEN_DAY_USED: f64 = 57.0;
const FIVE_HOUR_LEFT: i64 = 3 * HOUR;
const SEVEN_DAY_LEFT: i64 = 4 * DAY;
/// The plan windows were read this long ago.
const READING_AGE: i64 = MINUTE;

fn event(ts: i64, session: String, model: &str, repo: &str, cost: f64) -> UsageEvent {
    UsageEvent {
        event_id: format!("{ts}{session}{model}"),
        timestamp: ts,
        session_id: session,
        model: model.into(),
        repo: repo.into(),
        branch: "main".into(),
        agent: crate::harness::claude_code::ID.into(),
        input_tokens: (cost * INPUT_PER_USD) as u64,
        output_tokens: (cost * OUTPUT_PER_USD) as u64,
        cache_read_tokens: (cost * CACHE_READ_PER_USD) as u64,
        cost_usd: cost,
        ..UsageEvent::default()
    }
}

/// The events of the working days before `now` and a live session just before
/// it. The days count back from the UTC start of the day of `now`.
pub(super) fn events(now: i64) -> Vec<UsageEvent> {
    let today = now - now % DAY;
    let this_month_first = month_first_day(today / DAY);
    let last_month_first = month_first_day(this_month_first - 1);
    let this_month_days = today / DAY - this_month_first;
    let history_days = today / DAY - last_month_first;
    let mut events = Vec::new();
    for age in 1..=history_days {
        let start = today - age * DAY;
        let day = start / DAY;
        let weekday = (day + EPOCH_WEEKDAY_SHIFT).rem_euclid(WEEK_DAYS) as usize;
        let level = if age > this_month_days {
            PREVIOUS_MONTH_LEVEL
        } else {
            1.0
        };
        let week = (day + EPOCH_WEEKDAY_SHIFT).div_euclid(WEEK_DAYS) as usize;
        let spend = WEEKDAY_SPEND[weekday] * DAY_WOBBLE[week % DAY_WOBBLE.len()] * level;
        for (slot, (hour, share)) in WORK_HOURS.iter().enumerate() {
            let repo = PROJECTS[(day as usize + slot) % PROJECTS.len()];
            let session = format!("s-{day}-{}", slot / HOURS_PER_SESSION);
            let ts = start + hour * HOUR + slot as i64 * MINUTE;
            for (model, model_share) in MODEL_SHARES {
                let cost = spend * share * model_share;
                events.push(event(ts, session.clone(), model, repo, cost));
            }
        }
    }
    let (live_model, _) = MODEL_SHARES[0];
    for (ago, cost) in LIVE_EVENTS {
        events.push(event(
            now - ago,
            "s-live".into(),
            live_model,
            PROJECTS[0],
            cost,
        ));
    }
    events
}

/// The messages of the opened session, and the first one after a long break.
const SESSION_MESSAGES: i64 = 150;
const AFTER_BREAK: i64 = 60;
const BREAK: i64 = 65 * MINUTE;
/// The context of the opened session after its first message and after each
/// compaction, what a message adds on average, and where it compacts.
const CONTEXT_START: u64 = 28_000;
const CONTEXT_STEP: u64 = 3_200;
const CONTEXT_FULL: u64 = 170_000;
const REPLY_TOKENS: u64 = 900;

/// The messages of one session of `events` in detail, with the same times,
/// models and cost: its context grows, compacts, and is written again after a
/// break. Also gives the times of the compactions.
pub(super) fn session_messages(events: &[UsageEvent]) -> (Vec<UsageEvent>, Vec<i64>) {
    let times = || events.iter().map(|e| e.timestamp);
    let (Some(first), Some(last)) = (times().min(), times().max()) else {
        return Default::default();
    };
    let work = last - first - BREAK;
    let cost: f64 = events.iter().map(|e| e.cost_usd).sum();
    let mut out: Vec<UsageEvent> = Vec::new();
    let mut compactions = Vec::new();
    let mut context = CONTEXT_START;
    for i in 0..SESSION_MESSAGES {
        let rest = if i < AFTER_BREAK { 0 } else { BREAK };
        let at = first + rest + work * i / (SESSION_MESSAGES - 1);
        // Steps of zero to twice the average, so the chart is not a ruler line.
        let step = CONTEXT_STEP * (i as u64 * 7 % 5) / 2;
        context += step;
        let mut written = step + REPLY_TOKENS;
        if context > CONTEXT_FULL {
            compactions.push(at - 1);
            context = CONTEXT_START;
            written = CONTEXT_START;
        }
        if i == 0 || i == AFTER_BREAK {
            written = context;
        }
        let share = (i * 37 % SESSION_MESSAGES) as f64 / SESSION_MESSAGES as f64;
        let mut below = 0.0;
        let (model, _) = MODEL_SHARES
            .into_iter()
            .find(|(_, part)| {
                below += part;
                share < below
            })
            .unwrap_or(MODEL_SHARES[0]);
        out.push(UsageEvent {
            input_tokens: 0,
            output_tokens: REPLY_TOKENS * (1 + i as u64 * 3 % 4),
            cache_creation_tokens: written,
            cache_read_tokens: context - written.min(context),
            ..event(
                at,
                events[0].session_id.clone(),
                model,
                &events[0].repo,
                0.0,
            )
        });
    }
    let price = |e: &UsageEvent| crate::pricing::cost_usd(&e.model, &e.tokens()).unwrap_or(0.0);
    let total: f64 = out.iter().map(price).sum();
    for e in &mut out {
        e.cost_usd = price(e) * cost / total;
    }
    (out, compactions)
}

/// Name, requests and share of the month's spend.
const AGENTS: [(&str, u64, f64); 5] = [
    ("main", 412, 0.61),
    ("Explore", 96, 0.14),
    ("reviewer", 58, 0.13),
    ("test-writer", 31, 0.08),
    ("planner", 12, 0.04),
];
const SKILLS: [(&str, u64, f64); 5] = [
    ("implement", 74, 0.24),
    ("review", 41, 0.12),
    ("plan", 22, 0.07),
    ("debug", 17, 0.05),
    ("commit", 38, 0.02),
];
/// Name, calls, failures, average and longest time in milliseconds.
const TOOLS: [(&str, u64, u64, u64, u64); 7] = [
    ("Bash", 1_284, 61, 4_200, 118_000),
    ("Read", 1_120, 9, 38, 410),
    ("Edit", 640, 22, 55, 620),
    ("Grep", 388, 2, 120, 2_300),
    ("Agent", 97, 3, 84_000, 412_000),
    ("Write", 92, 1, 47, 380),
    ("WebFetch", 41, 5, 2_900, 14_000),
];
/// Last month's calls next to this month's, in percent.
const CALLS_BEFORE_PERCENT: u64 = 82;
const SLOWER_BEFORE_PERCENT: u64 = 6;

fn telemetry_groups(rows: &[(&str, u64, f64)], spend: f64) -> AgentView {
    let rows: Vec<Group> = rows
        .iter()
        .map(|(name, requests, share)| {
            let cost = spend * share;
            Group {
                key: name.to_string(),
                messages: *requests,
                input_tokens: (cost * INPUT_PER_USD) as u64,
                output_tokens: (cost * OUTPUT_PER_USD) as u64,
                cache_read_tokens: (cost * CACHE_READ_PER_USD) as u64,
                cost_usd: cost,
                ..Group::default()
            }
        })
        .collect();
    AgentView {
        cost_usd: rows.iter().map(|g| g.cost_usd).sum(),
        rows,
        ..AgentView::default()
    }
}

/// `slower` gives each tool an average time that much longer, in percent, times
/// its place in the list.
fn tools(percent: u64, slower: u64) -> Vec<ToolStat> {
    let part = |n: u64| n * percent / 100;
    TOOLS
        .iter()
        .zip(0..)
        .map(
            |((name, calls, failures, avg_ms, max_ms), place)| ToolStat {
                name: name.to_string(),
                calls: part(*calls),
                transcript_calls: 0,
                failures: part(*failures),
                outcomes: part(*calls),
                timed: part(*calls),
                total_ms: part(*calls) * avg_ms * (100 + place * slower) / 100,
                max_ms: *max_ms,
            },
        )
        .collect()
}

fn health(percent: u64) -> Health {
    let part = |n: u64| n * percent / 100;
    let tools = tools(percent, 0);
    Health {
        requests: part(609),
        api_ms: part(609) * 9_400,
        errors: part(14),
        retried: part(11),
        tool_calls: tools.iter().map(|t| t.calls).sum(),
        tool_failures: tools.iter().map(|t| t.failures).sum(),
        tool_ms: tools.iter().map(|t| t.total_ms).sum(),
        active_ms: part(68) * (HOUR as u64) * 1_000,
        lines_changed: part(18_420),
        commits: part(126),
        pull_requests: part(34),
    }
}

/// Fills in what `aetop setup` turns on: agents, skills, tools and health.
pub(super) fn add_telemetry(data: &mut Data) {
    let spend = data.totals.cost_usd;
    data.agents = telemetry_groups(&AGENTS, spend);
    data.skills = telemetry_groups(&SKILLS, spend);
    data.health = HealthView {
        tools: tools(100, 0),
        tools_before: tools(CALLS_BEFORE_PERCENT, SLOWER_BEFORE_PERCENT),
        now: health(100),
        before: Some(health(CALLS_BEFORE_PERCENT)),
    };
    data.telemetry_rows = true;
}

/// What the insights panels show, over the whole range.
pub(super) fn overview(now: i64) -> Overview {
    const HOUR: i64 = 3_600;
    let cause = |usd, times, sessions| Cause {
        usd,
        times,
        sessions,
    };
    let prompts = [
        (
            3,
            "web-app",
            29.84,
            212,
            "Move the checkout to the new payment API and keep the old one behind a flag",
        ),
        (
            27,
            "api-gateway",
            22.31,
            164,
            "The rate limiter drops good requests under load. Find the cause and fix it",
        ),
        (
            50,
            "web-app",
            18.02,
            141,
            "Write the tests for every page of the checkout",
        ),
        (
            74,
            "data-pipeline",
            16.47,
            118,
            "Why does the nightly import fail?",
        ),
        (
            98,
            "docs-site",
            12.10,
            96,
            "Upgrade the cluster and list what breaks",
        ),
        (
            121,
            "api-gateway",
            10.66,
            73,
            "Review the whole module and tell me what you would change",
        ),
        (
            146,
            "docs-site",
            8.95,
            61,
            "Rewrite the install page. It is too long",
        ),
        (
            170,
            "data-pipeline",
            7.58,
            44,
            "The test is slow. Can it use a smaller file?",
        ),
    ];
    let sessions = [
        (
            3,
            "web-app",
            64.90,
            15.12,
            Some("Compact before the context passes 200K"),
        ),
        (
            27,
            "api-gateway",
            49.42,
            11.87,
            Some("Start a new session after a long break"),
        ),
        (
            74,
            "data-pipeline",
            38.75,
            6.04,
            Some("Name the file and the error"),
        ),
        (98, "docs-site", 27.33, 0.0, None),
        (
            121,
            "api-gateway",
            21.08,
            1.61,
            Some("Ask for one change at a time"),
        ),
        (146, "docs-site", 14.86, 0.0, None),
    ];
    let tools = [
        ("Bash", 1_204, 58, 5, 14),
        ("Edit", 866, 21, 3, 9),
        ("Read", 1_530, 12, 2, 7),
        ("WebFetch", 41, 6, 4, 3),
        ("Grep", 402, 3, 1, 3),
    ];
    Overview {
        keeps_history: true,
        cost_usd: 533.05,
        pauses: cause(41.37, 31, 12),
        large_context: cause(29.75, 418, 6),
        prompts: prompts
            .map(|(hours, repo, cost_usd, messages, text)| TopPrompt {
                session: format!("{repo}-{hours}"),
                repo: repo.into(),
                at: now - hours * HOUR,
                text: text.into(),
                cost_usd,
                messages,
            })
            .to_vec(),
        sessions: sessions
            .map(|(hours, repo, cost_usd, avoidable_usd, tip)| TopSession {
                id: format!("{repo}-{hours}"),
                repo: repo.into(),
                last: now - hours * HOUR,
                cost_usd,
                avoidable_usd,
                tip: tip.map(str::to_string),
            })
            .to_vec(),
        tools: tools
            .map(|(tool, calls, failed, in_a_row, sessions)| ToolFailures {
                tool: tool.into(),
                calls,
                failed,
                in_a_row,
                sessions,
            })
            .to_vec(),
    }
}

/// What was said in one session, as seconds before `now`.
pub(super) fn conversation(now: i64) -> Conversation {
    let entries = [
        (1_740, Speaker::You, "The login page logs people out after a refresh. Can you find out why and fix it?"),
        (1_731, Speaker::Agent, "I will read how the session is stored, then reproduce the problem with a test."),
        (1_728, Speaker::Tool, "Grep  refresh_token"),
        (1_724, Speaker::Tool, "Read  src/auth/session.rs"),
        (1_719, Speaker::Tool, "Read  src/auth/cookie.rs"),
        (1_690, Speaker::Agent, "The cookie is written without a lifetime, so the browser drops it when the page reloads.\n\n    Cookie::build(\"session\", token).http_only(true)\n\nI will add a failing test first, then set the lifetime from the token."),
        (1_655, Speaker::Tool, "Edit  tests/login.rs"),
        (1_632, Speaker::Tool, "Bash  Run the login tests"),
        (1_610, Speaker::Tool, "Edit  src/auth/cookie.rs"),
        (1_584, Speaker::Tool, "Bash  Run the login tests"),
        (1_560, Speaker::Agent, "Fixed. The session cookie now lives as long as its token, and the new test covers a refresh. All 48 tests pass."),
        (900, Speaker::You, "Good. Does the admin page have the same problem?"),
        (884, Speaker::Tool, "Grep  Cookie::build"),
        (871, Speaker::Tool, "Read  src/admin/login.rs"),
        (850, Speaker::Agent, "Yes, it builds the same cookie by hand. I moved both pages to one function, and the admin page has a test too."),
        (300, Speaker::You, "Commit it and open a pull request."),
        (288, Speaker::Tool, "Bash  Commit the fix"),
        (270, Speaker::Tool, "Bash  Open the pull request"),
        (20, Speaker::Agent, "The pull request is open and its checks are running."),
    ];
    Conversation {
        agent: "Claude".to_string(),
        entries: entries
            .into_iter()
            .map(|(ago, speaker, text)| Entry {
                image: None,
                at: now - ago,
                speaker,
                text: text.to_string(),
            })
            .collect(),
    }
}

/// The plan windows and the monthly budget a user of the pictures would have.
pub(super) fn sources(now: i64) -> Sources {
    let reading = |window, used_percent, left| LimitRow {
        harness: crate::harness::claude_code::ID.to_string(),
        window,
        source: store::Source::Probe,
        used_percent,
        resets_at: now + left,
        read_at: now - READING_AGE,
    };
    Sources {
        readings: vec![
            reading(store::Window::FiveHour, FIVE_HOUR_USED, FIVE_HOUR_LEFT),
            reading(store::Window::SevenDay, SEVEN_DAY_USED, SEVEN_DAY_LEFT),
        ],
        budgets: vec![(LimitPeriod::Monthly, MONTHLY_BUDGET)],
        ..Sources::default()
    }
}
