// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Session details panel: the figures of the session selected in the Live
//! sessions or the Sessions panel, over its whole life and not only the range.
//! Under them are its prompts, each with what it cost. A large panel draws the
//! charts of `session_charts` instead. The store and the transcript are read on
//! threads of their own, so moving through the sessions never waits on the
//! store, and the figures never wait on a long transcript.

use super::app::App;
use super::burnup::braille_ok;
use super::fmt::{compact, fit, money, month_day, percent};
use super::frame;
use super::panels::{age, short_model, METER, METER_THIN};
use super::session_charts;
use super::theme::{Ink, Palette, PaletteExt};
use crate::aggregate::date_key;
use crate::conversation::{Conversation, Mark, Marked, Speaker, IMAGE_LABEL};
use crate::price_table::CostParts;
use crate::query::{clock, day_of, short_id};
use crate::run::Paths;
use crate::util::store::Connection;
use crate::UsageEvent;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// How long a read waits on a writer before it gives up.
const READ_WAIT: Duration = Duration::from_millis(300);
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// One model of a session.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelUse {
    pub model: String,
    pub messages: usize,
    pub cost_usd: f64,
}

/// What one session did and what it cost.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionDetails {
    pub agent: String,
    pub repo: String,
    pub branch: String,
    pub first: i64,
    pub last: i64,
    pub messages: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_write_tokens: u64,
    pub cache_read_tokens: u64,
    /// The prompt size of the newest message.
    pub context_tokens: u64,
    pub cost_usd: f64,
    /// Messages whose model has no price, counted as $0.
    pub unpriced: usize,
    /// The dearest first.
    pub models: Vec<ModelUse>,
    /// The agents and the skills the session called, the most used first.
    pub agents: Vec<(String, u64)>,
    pub skills: Vec<(String, u64)>,
    /// The messages, oldest first.
    pub uses: Vec<Use>,
    /// The cost by kind of token.
    pub paid: CostParts,
    pub breaks: Breaks,
}

/// One message of a session.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Use {
    pub at: i64,
    pub cost_usd: f64,
    pub prompt_tokens: u64,
}

/// The pauses after which the cache was gone and most of the prompt was
/// written to it again, with what those writes cost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Breaks {
    pub count: usize,
    pub cost_usd: f64,
}

/// The longest time a prompt stays in the cache.
const CACHE_LIFE: i64 = HOUR;
/// A smaller rewrite is the start of a subagent more often than a lost cache.
const REBUILD_TOKENS: u64 = 20_000;

/// The cost of a message by kind of token, scaled to the cost it was stored
/// with, which can come from telemetry. Nothing for a model without a price.
fn parts_of(e: &UsageEvent) -> CostParts {
    let parts = crate::pricing::cost_parts(&e.model, &e.tokens()).unwrap_or_default();
    let total = parts.total();
    if total <= 0.0 {
        return CostParts::default();
    }
    let scale = e.cost_usd / total;
    CostParts {
        input: parts.input * scale,
        output: parts.output * scale,
        cache_write: parts.cache_write * scale,
        cache_read: parts.cache_read * scale,
    }
}

/// What the transcript of a session shows beside its usage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Activity {
    /// Oldest first.
    pub prompts: Vec<Prompt>,
    /// The tools the main agent called, the most used first.
    pub tools: Vec<(String, u64)>,
    /// The calls that failed, `None` when the transcript does not say.
    pub failed: Option<u64>,
    /// When the context was compacted, oldest first.
    pub compactions: Vec<i64>,
    /// The prompt tokens of the main agent over time, empty when the
    /// transcript does not say.
    pub context: Vec<(i64, u64)>,
}

impl Activity {
    pub fn of(marked: &Marked) -> Activity {
        let mut tools: BTreeMap<&str, u64> = BTreeMap::new();
        for e in &marked.conversation.entries {
            if e.speaker == Speaker::Tool && e.text != IMAGE_LABEL {
                let name = e.text.split("  ").next().unwrap_or_default();
                *tools.entry(name).or_default() += 1;
            }
        }
        let mut tools: Vec<_> = tools.into_iter().map(|(n, c)| (n.to_string(), c)).collect();
        tools.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let mut out = Activity {
            prompts: prompts_of(&marked.conversation),
            tools,
            failed: marked.knows_failures.then_some(0),
            ..Activity::default()
        };
        for mark in &marked.marks {
            match *mark {
                Mark::Compacted(at) => out.compactions.push(at),
                Mark::Context(at, tokens) => out.context.push((at, tokens)),
                Mark::Failed(n) => out.failed = out.failed.map(|sum| sum + n),
            }
        }
        out.compactions.sort_unstable();
        out.context.sort_by_key(|(at, _)| *at);
        out
    }

    /// The number of tool calls.
    pub fn calls(&self) -> u64 {
        self.tools.iter().map(|(_, count)| count).sum()
    }
}

/// The characters kept of a prompt, more than one row can show.
const PROMPT_TEXT: usize = 300;

/// What Claude Code writes in the user's place when a reply is stopped.
const INTERRUPTED: &str = "[Request interrupted by user";

/// One prompt of a session, on one line.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub at: i64,
    pub text: String,
}

/// `text` with each run of blanks and line ends as one space, and without the
/// control characters that could move the cursor of the terminal.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").replace(char::is_control, "")
}

/// The prompts of a conversation, oldest first.
fn prompts_of(conversation: &Conversation) -> Vec<Prompt> {
    conversation
        .entries
        .iter()
        .filter(|e| e.speaker == Speaker::You && e.text != IMAGE_LABEL)
        .filter(|e| !e.text.starts_with(INTERRUPTED))
        .map(|e| Prompt {
            at: e.at,
            text: fit(&one_line(&e.text), PROMPT_TEXT),
        })
        .collect()
}

/// What each prompt cost: the messages from it until the next one. Both lists
/// are oldest first, and messages before the first prompt count for none.
fn prompt_costs(prompts: &[Prompt], uses: &[Use]) -> Vec<f64> {
    let from = |at: i64| uses.partition_point(|u| u.at < at);
    prompts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let end = prompts.get(i + 1).map_or(uses.len(), |next| from(next.at));
            uses[from(p.at)..end].iter().map(|u| u.cost_usd).sum()
        })
        .collect()
}

fn prompt_tokens(e: &UsageEvent) -> u64 {
    e.input_tokens + e.cache_creation_tokens + e.cache_read_tokens
}

impl SessionDetails {
    /// Adds up the events of one session, `None` without any.
    pub fn of(events: &[UsageEvent]) -> Option<SessionDetails> {
        let newest = events.iter().max_by_key(|e| e.timestamp)?;
        let mut models: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
        for e in events {
            let slot = models.entry(e.model.as_str()).or_default();
            slot.0 += 1;
            slot.1 += e.cost_usd;
        }
        let mut models: Vec<ModelUse> = models
            .into_iter()
            .map(|(model, (messages, cost_usd))| ModelUse {
                model: model.to_string(),
                messages,
                cost_usd,
            })
            .collect();
        models.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then(b.messages.cmp(&a.messages))
        });
        let sum = |f: fn(&UsageEvent) -> u64| events.iter().map(f).sum();
        let mut ordered: Vec<&UsageEvent> = events.iter().collect();
        ordered.sort_by_key(|e| e.timestamp);
        let mut paid = CostParts::default();
        let mut breaks = Breaks::default();
        let mut before = None;
        for e in &ordered {
            let parts = parts_of(e);
            paid.input += parts.input;
            paid.output += parts.output;
            paid.cache_write += parts.cache_write;
            paid.cache_read += parts.cache_read;
            let written = e.cache_creation_tokens;
            let paused = before.is_some_and(|b| e.timestamp - b >= CACHE_LIFE);
            if paused && written >= REBUILD_TOKENS && written * 2 > prompt_tokens(e) {
                breaks.count += 1;
                breaks.cost_usd += parts.cache_write;
            }
            before = Some(e.timestamp);
        }
        let uses = ordered
            .iter()
            .map(|e| Use {
                at: e.timestamp,
                cost_usd: e.cost_usd,
                prompt_tokens: prompt_tokens(e),
            })
            .collect();
        Some(SessionDetails {
            agent: newest.agent.clone(),
            repo: newest.repo.clone(),
            branch: newest.branch.clone(),
            first: events.iter().map(|e| e.timestamp).min().unwrap_or(0),
            last: newest.timestamp,
            messages: events.len(),
            input_tokens: sum(|e| e.input_tokens),
            output_tokens: sum(|e| e.output_tokens),
            cache_write_tokens: sum(|e| e.cache_creation_tokens),
            cache_read_tokens: sum(|e| e.cache_read_tokens),
            context_tokens: prompt_tokens(newest),
            cost_usd: events.iter().map(|e| e.cost_usd).sum(),
            unpriced: events.iter().filter(|e| e.unpriced).count(),
            models,
            agents: Vec::new(),
            skills: Vec::new(),
            uses,
            paid,
            breaks,
        })
    }

    /// The share of the prompt tokens that came from the cache, 0 to 1.
    pub(super) fn cache_hit(&self) -> f64 {
        let prompt = self.input_tokens + self.cache_write_tokens + self.cache_read_tokens;
        self.cache_read_tokens as f64 / prompt.max(1) as f64
    }
}

/// A session with what was read for it, or why nothing was.
pub type Loaded = (String, Result<SessionDetails, String>);

/// A session with what its transcript shows, or why nothing was read.
pub type LoadedActivity = (String, Result<Activity, String>);

/// The session to show, and the account the figures belong to.
#[derive(Debug, Clone, PartialEq)]
struct Wanted {
    id: String,
    account: Option<String>,
    /// The time of the snapshot on the screen, so a new one reads again.
    at: i64,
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

fn read(db: &Path, wanted: &Wanted) -> Result<SessionDetails, String> {
    let conn = crate::db::open_read_only(db, READ_WAIT)?;
    let mut events =
        crate::db::load_usage_events_of_sessions(&conn, std::slice::from_ref(&wanted.id))?;
    super::account::keep(&mut events, wanted.account.as_deref());
    let mut details = SessionDetails::of(&events)
        .ok_or("This machine does not have the messages of the session.")?;
    details.agents = calls(&conn, &wanted.id, crate::ToolKind::Agent)?;
    details.skills = calls(&conn, &wanted.id, crate::ToolKind::Skill)?;
    Ok(details)
}

/// Reads the selected session, with one read of each kind at a time.
pub(super) struct Reader {
    paths: Paths,
    asked: Option<Wanted>,
    reply: Option<Receiver<Loaded>>,
    /// The session and its newest message when its prompts were last read. A
    /// transcript can be over 100 MB, so it is read again only for a new one.
    prompts_asked: Option<(String, i64)>,
    prompts_reply: Option<Receiver<LoadedActivity>>,
}

/// The answer on `reply`, which is dropped once it came or its thread ended.
fn take<T>(reply: &mut Option<Receiver<T>>) -> Option<T> {
    match reply.as_ref()?.try_recv() {
        Ok(answer) => {
            *reply = None;
            Some(answer)
        }
        Err(TryRecvError::Disconnected) => {
            *reply = None;
            None
        }
        Err(TryRecvError::Empty) => None,
    }
}

impl Reader {
    pub(super) fn new(paths: Paths) -> Reader {
        Reader {
            paths,
            asked: None,
            reply: None,
            prompts_asked: None,
            prompts_reply: None,
        }
    }

    /// Whether a read is on its way.
    pub(super) fn busy(&self) -> bool {
        self.reply.is_some() || self.prompts_reply.is_some()
    }

    /// Puts the finished reads on `app` and starts the next ones when the
    /// screen shows another session or newer data. True when `app` changed.
    pub(super) fn poll(&mut self, app: &mut App) -> bool {
        let mut changed = false;
        if let Some(loaded) = take(&mut self.reply) {
            app.session = Some(loaded);
            changed = true;
        }
        if let Some(prompts) = take(&mut self.prompts_reply) {
            app.session_activity = Some(prompts);
            changed = true;
        }
        let Some(wanted) = wanted(app) else {
            return changed;
        };
        self.ask_prompts(app, &wanted.id);
        if self.reply.is_none() && self.asked.as_ref() != Some(&wanted) {
            self.asked = Some(wanted.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let db = self.paths.db.clone();
            std::thread::spawn(move || {
                let details = read(&db, &wanted);
                let _ = tx.send((wanted.id, details));
            });
            self.reply = Some(rx);
        }
        changed
    }

    /// Reads the prompts of session `id` once its figures are there.
    fn ask_prompts(&mut self, app: &App, id: &str) {
        let last = match &app.session {
            Some((of, Ok(d))) if of == id => d.last,
            _ => return,
        };
        let asked = Some((id.to_string(), last));
        if self.prompts_reply.is_some() || self.prompts_asked == asked {
            return;
        }
        self.prompts_asked = asked;
        let (tx, rx) = std::sync::mpsc::channel();
        let (paths, id) = (self.paths.clone(), id.to_string());
        std::thread::spawn(move || {
            let activity = crate::conversation::read_marked(&paths, &id).map(|m| Activity::of(&m));
            let _ = tx.send((id, activity));
        });
        self.prompts_reply = Some(rx);
    }
}

fn wanted(app: &App) -> Option<Wanted> {
    if !app.tab_ids().contains(&super::layout::PanelId::Session) {
        return None;
    }
    let data = app.data.as_ref()?;
    Some(Wanted {
        id: app.selected_session()?,
        account: data.accounts.key.clone(),
        at: data.now,
    })
}

/// `3d 8h`, `2h 5m`, `12m`: how long a session went on.
pub(super) fn span(seconds: i64) -> String {
    let s = seconds.max(0);
    match s {
        _ if s >= DAY => format!("{}d {}h", s / DAY, s % DAY / HOUR),
        _ if s >= HOUR => format!("{}h {}m", s / HOUR, s % HOUR / MINUTE),
        _ => format!("{}m", s / MINUTE),
    }
}

pub(super) fn day_and_time(ts: i64) -> String {
    format!("{} {}", month_day(&date_key(day_of(ts))), &clock(ts)[..5])
}

/// `a 12, b 3, 4 more`, as many as fit `width`.
pub(super) fn listed(calls: &[(String, u64)], width: usize) -> String {
    let mut text = String::new();
    for (i, (name, count)) in calls.iter().enumerate() {
        let gap = if i == 0 { "" } else { ", " };
        let next = format!("{text}{gap}{name} {count}");
        let left = calls.len() - i - 1;
        let more = if left == 0 {
            String::new()
        } else {
            format!(", {left} more")
        };
        if next.chars().count() + more.chars().count() > width && i > 0 {
            return fit(&format!("{text}, {} more", left + 1), width);
        }
        text = next;
    }
    fit(&text, width)
}

/// The rows a list of calls needs to get one row for each name.
const LIST_ROWS: usize = 6;

/// One row for each name with its count, at most `rows` of them.
fn call_rows(
    calls: &[(String, u64)],
    width: usize,
    rows: usize,
    quiet: &impl Fn(String) -> Span<'static>,
) -> Vec<Line<'static>> {
    let shown = if calls.len() > rows {
        rows.saturating_sub(1)
    } else {
        calls.len()
    };
    let name_width = width.saturating_sub(CALL_COUNT);
    let mut out: Vec<Line> = calls[..shown]
        .iter()
        .map(|(name, count)| {
            Line::raw(format!(
                "{:<name_width$}{count:>CALL_COUNT$}",
                fit(name, name_width)
            ))
        })
        .collect();
    if shown < calls.len() {
        out.push(Line::from(quiet(format!("{} more", calls.len() - shown))));
    }
    out
}

/// The columns of a label and of the figure after it.
const LABEL: usize = 11;
const FIGURE: usize = 9;
/// The fewest blank columns between two figures on a line.
const PAIR_GAP: usize = 2;
/// The width the figures, the models and the calls share, so they end in one column.
const TABLE_WIDTH: usize = 48;
const MODEL_METER: usize = 12;
/// The columns of the count of an agent or a skill.
const CALL_COUNT: usize = 6;
/// The columns the figures of a model take beside its name.
const MODEL_FIGURES: usize = 16;

fn lines(
    d: &SessionDetails,
    now: i64,
    width: usize,
    height: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    let fg = |ink: Ink| Style::default().fg(pal.color(ink));
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let quiet = |text: String| Span::styled(text, fg(pal.inactive));

    let repo = fit(&d.repo, width);
    let branch = fit(&d.branch, width.saturating_sub(repo.chars().count() + 2));
    let mut out = vec![Line::from(vec![
        Span::styled(repo, bold),
        quiet(format!("  {branch}")),
    ])];
    let when = format!(
        "{}, last {} ago, over {}",
        day_and_time(d.first),
        age(now - d.last),
        span(d.last - d.first)
    );
    out.push(Line::from(quiet(fit(&when, width))));
    out.push(Line::default());

    let per_message = d.cost_usd / d.messages.max(1) as f64;
    let figures = [
        ("cost", money(d.cost_usd)),
        ("messages", d.messages.to_string()),
        ("a message", money(per_message)),
        ("context", compact(d.context_tokens)),
        ("input", compact(d.input_tokens)),
        ("output", compact(d.output_tokens)),
        ("cache read", compact(d.cache_read_tokens)),
        ("cache write", compact(d.cache_write_tokens)),
        ("cache hit", percent(d.cache_hit())),
        ("unpriced", d.unpriced.to_string()),
    ];
    let table = width.min(TABLE_WIDTH);
    let columns = if table >= 2 * (LABEL + FIGURE) + PAIR_GAP {
        2
    } else {
        1
    };
    let shown = figures.len() - usize::from(d.unpriced == 0);
    for row in figures[..shown].chunks(columns) {
        let mut spans = Vec::new();
        for (i, (name, value)) in row.iter().enumerate() {
            let gap = if i == 0 {
                0
            } else {
                table - 2 * (LABEL + FIGURE)
            };
            spans.push(quiet(format!("{:gap$}{name:<LABEL$}", "")));
            spans.push(Span::styled(format!("{value:>FIGURE$}"), bold));
        }
        out.push(Line::from(spans));
    }

    out.push(Line::default());
    let wide = table >= 2 * (LABEL + FIGURE);
    let meter = if wide { MODEL_METER + 2 } else { 0 };
    let name_width = table.saturating_sub(MODEL_FIGURES + meter);
    for m in &d.models {
        let mut spans = vec![
            Span::raw(format!(
                "{:<name_width$}",
                fit(short_model(&m.model), name_width)
            )),
            quiet(format!("{:>6}", m.messages)),
            Span::styled(format!("{:>10}", money(m.cost_usd)), bold),
        ];
        if wide {
            let share = if d.cost_usd > 0.0 {
                m.cost_usd / d.cost_usd
            } else {
                0.0
            };
            let on = ((share * MODEL_METER as f64).round() as usize).min(MODEL_METER);
            spans.push(Span::raw("  "));
            spans.push(Span::styled(METER.repeat(on), fg(pal.hi)));
            spans.push(Span::styled(
                METER_THIN.repeat(MODEL_METER - on),
                fg(pal.track),
            ));
        }
        out.push(Line::from(spans));
    }

    let used: Vec<_> = [("agents", &d.agents), ("skills", &d.skills)]
        .into_iter()
        .filter(|(_, calls)| !calls.is_empty())
        .collect();
    // Each list gets a title, a blank row and its share of the rows left.
    for (i, (name, calls)) in used.iter().enumerate() {
        let share = height.saturating_sub(out.len()) / (used.len() - i);
        if share >= LIST_ROWS {
            out.push(Line::default());
            out.push(Line::from(quiet((*name).to_string())));
            out.extend(call_rows(calls, table, share - 2, &quiet));
            continue;
        }
        if i == 0 {
            out.push(Line::default());
        }
        out.push(Line::from(vec![
            quiet(format!("{name:<LABEL$}")),
            Span::raw(listed(calls, width.saturating_sub(LABEL))),
        ]));
    }
    // A short panel gives up its blank rows first, then the rows at the end.
    if out.len() > height {
        out.retain(|line| line.width() > 0);
    }
    out
}

/// The fewest rows worth giving the prompts under the figures.
pub(super) const PROMPTS_ROWS: usize = 4;
/// A panel this tall keeps a third of its rows for the prompts under the
/// figures, so a long list of agents and skills leaves them their room.
const STACKED_ROWS: usize = 24;
/// The columns of the day and time, and of the cost of a prompt.
const PROMPT_WHEN: usize = 12;
const PROMPT_COST: usize = 9;
/// The narrowest meter of a prompt. A wide panel gives it a tenth of its columns.
const PROMPT_METER: usize = 8;
/// The fewest columns of text a prompt keeps before it gives up its meter.
const PROMPT_WORDS: usize = 30;

/// The prompts with what each one cost, the dearest first, in `rows` rows.
fn prompt_lines(
    prompts: &[Prompt],
    uses: &[Use],
    width: usize,
    rows: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    let fg = |ink: Ink| Style::default().fg(pal.color(ink));
    let quiet = |text: String| Span::styled(text, fg(pal.inactive));
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let mut ranked: Vec<(&Prompt, f64)> = prompts.iter().zip(prompt_costs(prompts, uses)).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.at.cmp(&a.0.at)));
    let dearest = ranked.first().map_or(0.0, |(_, cost)| *cost);
    let mut out = vec![Line::from(vec![
        Span::styled("Costliest prompts", bold),
        quiet(format!("  of {}", prompts.len())),
    ])];
    let fixed = PROMPT_WHEN + PROMPT_COST + 2;
    let meter = PROMPT_METER.max(width / 10);
    let metered = width >= fixed + meter + 2 + PROMPT_WORDS;
    let words = width.saturating_sub(fixed + if metered { meter + 2 } else { 0 });
    for (prompt, cost) in ranked.into_iter().take(rows.saturating_sub(out.len())) {
        let mut spans = vec![
            quiet(format!("{:<PROMPT_WHEN$}", day_and_time(prompt.at))),
            Span::styled(format!("{:>PROMPT_COST$}  ", money(cost)), bold),
        ];
        if metered {
            let share = if dearest > 0.0 { cost / dearest } else { 0.0 };
            let on = ((share * meter as f64).round() as usize).min(meter);
            spans.push(Span::styled(METER.repeat(on), fg(pal.hi)));
            spans.push(Span::styled(
                format!("{}  ", METER_THIN.repeat(meter - on)),
                fg(pal.track),
            ));
        }
        spans.push(Span::raw(fit(&prompt.text, words)));
        out.push(Line::from(spans));
    }
    out
}

/// The prompts of a session, or one line that says why there are none.
pub(super) fn prompts_or_note(
    activity: Option<&Result<Activity, String>>,
    d: &SessionDetails,
    width: usize,
    rows: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    let note = |text: &str| vec![Line::from(frame::dim(pal, fit(text, width)))];
    match activity {
        Some(Ok(a)) => prompt_lines(&a.prompts, &d.uses, width, rows, pal),
        Some(Err(why)) => note(why),
        None => note("Reading the transcript..."),
    }
}

/// Draws the charts in a panel that has the room, else the figures with the
/// prompts under them.
fn render_session(
    screen: &mut Frame,
    inner: Rect,
    d: &SessionDetails,
    activity: Option<&Result<Activity, String>>,
    now: i64,
    dots: bool,
    pal: &Palette,
) {
    if session_charts::fits(inner) {
        return session_charts::render(screen, inner, d, activity, now, dots, pal);
    }
    let (width, rows) = (usize::from(inner.width), usize::from(inner.height));
    let kept = if rows >= STACKED_ROWS { rows / 3 } else { 0 };
    let mut text = lines(d, now, width, rows - kept, pal);
    let left = rows.saturating_sub(text.len() + 1);
    if left >= PROMPTS_ROWS {
        text.push(Line::default());
        text.extend(prompts_or_note(activity, d, width, left, pal));
    }
    screen.render_widget(Paragraph::new(text), inner);
}

pub(super) fn render(screen: &mut Frame, area: Rect, app: &App, now: i64, pal: &Palette) {
    let id = app.selected_session();
    let loaded = app
        .session
        .as_ref()
        .filter(|(of, _)| Some(of) == id.as_ref())
        .map(|(_, details)| details);
    let mut notes = Vec::new();
    if loaded.is_some() {
        let key = Style::default()
            .fg(pal.color(pal.hi))
            .add_modifier(Modifier::BOLD);
        let mut read = frame::dim(pal, " read it");
        read.insert(0, Span::styled("Enter", key));
        notes.push(read);
    }
    if let Some(id) = &id {
        notes.push(frame::dim(pal, short_id(id)));
    }
    if let Some(Ok(d)) = loaded {
        notes.push(frame::dim(pal, d.agent.clone()));
    }
    let block = frame::panel(pal, area, "Session details", notes, false);
    let inner = block.inner(area);
    screen.render_widget(block, area);
    let note = match (&id, loaded) {
        (Some(id), Some(Ok(d))) => {
            let activity = app.session_activity.as_ref();
            let activity = activity.filter(|(of, _)| of == id).map(|(_, a)| a);
            let dots = braille_ok(app.icon, pal.mono, app.dots_off);
            return render_session(screen, inner, d, activity, now, dots, pal);
        }
        (_, Some(Err(why))) => why.clone(),
        (Some(_), None) => "Reading the session...".to_string(),
        (None, _) => "No session to show.".to_string(),
    };
    let text = Paragraph::new(Line::from(frame::dim(pal, note)));
    screen.render_widget(text.wrap(ratatui::widgets::Wrap { trim: false }), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::layout::Layout;
    use crate::ToolKind;

    const NOW: i64 = 1_788_400_000;

    fn event(ts: i64, model: &str, cost: f64) -> UsageEvent {
        UsageEvent {
            event_id: format!("{ts}{model}"),
            timestamp: ts,
            session_id: "one".into(),
            account: "a".into(),
            agent: "claude-code".into(),
            model: model.into(),
            repo: "alpha".into(),
            branch: "main".into(),
            input_tokens: 10,
            output_tokens: 5,
            cache_creation_tokens: 10,
            cache_read_tokens: 80,
            cost_usd: cost,
            ..UsageEvent::default()
        }
    }

    #[test]
    fn a_session_adds_up_its_messages_and_ranks_its_models_by_cost() {
        let events = [
            event(NOW - 7_300, "haiku", 1.0),
            event(NOW - 100, "opus", 3.0),
        ];

        let d = SessionDetails::of(&events).unwrap();

        assert_eq!((d.messages, d.first, d.last), (2, NOW - 7_300, NOW - 100));
        assert_eq!((d.context_tokens, d.cache_read_tokens), (100, 160));
        assert!((d.cost_usd - 4.0).abs() < 1e-9 && (d.cache_hit() - 0.8).abs() < 1e-9);
        assert_eq!(d.models[0].model, "opus");
        assert_eq!(SessionDetails::of(&[]), None);
    }

    #[test]
    fn a_span_reads_in_its_two_largest_units() {
        for (seconds, want) in [
            (-5, "0m"),
            (12 * MINUTE, "12m"),
            (2 * HOUR + 5 * MINUTE, "2h 5m"),
            (3 * DAY + 8 * HOUR, "3d 8h"),
        ] {
            assert_eq!(span(seconds), want);
        }
    }

    #[test]
    fn a_list_of_calls_that_does_not_fit_says_how_many_are_left() {
        let calls = [
            ("alpha".to_string(), 12),
            ("beta".into(), 3),
            ("gamma".into(), 1),
        ];

        assert_eq!(listed(&calls, 40), "alpha 12, beta 3, gamma 1");
        assert_eq!(listed(&calls, 18), "alpha 12, 2 more");
        assert_eq!(listed(&[], 18), "");
        for width in 1..30 {
            assert!(listed(&calls, width).chars().count() <= width, "{width}");
        }
    }

    #[test]
    fn a_short_panel_keeps_the_figures_and_drops_the_blank_rows() {
        let d = SessionDetails::of(&[event(NOW - 60, "opus", 3.0)]).unwrap();
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());

        let tall = lines(&d, NOW, 60, 20, &pal);
        let short = lines(&d, NOW, 60, 6, &pal);

        assert!(tall.iter().any(|l| l.width() == 0));
        assert!(short.iter().all(|l| l.width() > 0));
        assert!(short[2].to_string().contains("$3.00"), "{:?}", short[2]);
    }

    #[test]
    fn a_tall_panel_lists_each_call_and_never_grows_past_its_height() {
        let mut d = SessionDetails::of(&[event(NOW - 60, "opus", 3.0)]).unwrap();
        d.agents = (0..9).map(|i| (format!("agent-{i}"), 9 - i)).collect();
        d.skills = vec![("plan".into(), 1)];
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());

        let text = lines(&d, NOW, 60, 24, &pal);
        let rows: Vec<String> = text.iter().map(ToString::to_string).collect();

        assert!(rows.iter().any(|r| r.starts_with("agent-0")), "{rows:?}");
        assert!(rows.iter().any(|r| r.ends_with(" more")), "{rows:?}");
        for height in 12..60 {
            assert!(lines(&d, NOW, 60, height, &pal).len() <= height, "{height}");
        }
    }

    #[test]
    fn a_wide_panel_ends_the_figures_the_models_and_the_calls_in_one_column() {
        let mut d = SessionDetails::of(&[event(NOW - 60, "opus", 3.0)]).unwrap();
        d.agents = vec![("Explore".into(), 3)];
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());

        let rows: Vec<String> = lines(&d, NOW, 150, 40, &pal)
            .iter()
            .map(ToString::to_string)
            .collect();

        for start in ["cost", "opus", "Explore"] {
            let row = rows.iter().find(|r| r.starts_with(start)).unwrap();
            assert_eq!(row.chars().count(), TABLE_WIDTH, "{row:?}");
        }
    }

    fn prompt(at: i64, text: &str) -> Prompt {
        Prompt {
            at,
            text: text.into(),
        }
    }

    fn used((at, cost_usd): (i64, f64)) -> Use {
        Use {
            at,
            cost_usd,
            prompt_tokens: 0,
        }
    }

    #[test]
    fn a_prompt_costs_the_messages_until_the_next_one() {
        let prompts = [prompt(10, "a"), prompt(20, "b"), prompt(30, "c")];
        let uses = [(5, 9.0), (10, 1.0), (19, 2.0), (20, 4.0), (40, 8.0)].map(used);

        assert_eq!(prompt_costs(&prompts, &uses), [3.0, 4.0, 8.0]);
        assert_eq!(prompt_costs(&prompts, &[]), [0.0, 0.0, 0.0]);
        assert!(prompt_costs(&[], &uses).is_empty());
    }

    #[test]
    fn the_prompts_are_what_the_user_wrote_each_on_one_line() {
        let said = |speaker, text: &str| crate::conversation::Entry {
            at: NOW,
            speaker,
            text: text.into(),
            image: None,
        };
        let conversation = Conversation {
            agent: "Claude".into(),
            entries: vec![
                said(Speaker::You, "fix\n\n  this"),
                said(Speaker::You, IMAGE_LABEL),
                said(Speaker::You, "[Request interrupted by user for tool use]"),
                said(Speaker::Agent, "done"),
                said(Speaker::Tool, "Bash  ls"),
            ],
        };

        assert_eq!(prompts_of(&conversation), [prompt(NOW, "fix this")]);
    }

    #[test]
    fn the_prompts_run_dearest_first_and_stay_in_their_room() {
        let prompts: Vec<Prompt> = (0..20)
            .map(|i| {
                prompt(
                    NOW + i * MINUTE,
                    &format!("question {i} {}", "word ".repeat(40)),
                )
            })
            .collect();
        let uses = [(NOW, 1.0), (NOW + 19 * MINUTE, 2.0)].map(used);
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());

        for (width, rows) in [(40, 5), (60, 10), (120, 40)] {
            let text = prompt_lines(&prompts, &uses, width, rows, &pal);
            let text: Vec<String> = text.iter().map(ToString::to_string).collect();
            assert_eq!(text.len(), rows.min(prompts.len() + 1), "{text:?}");
            assert!(text.iter().all(|r| r.chars().count() <= width), "{text:?}");
            assert!(text[1].contains("$2.00") && text[1].contains("question 19"));
            assert!(text[2].contains("$1.00") && text[2].contains("question 0 "));
        }
    }

    #[test]
    fn a_small_panel_puts_the_prompts_under_the_figures_and_a_large_one_draws_the_charts() {
        // Arrange
        let events = [event(NOW - 60, "claude-opus-5", 3.0)];
        let mut app = App::new(crate::query::Range::All);
        let live = Default::default();
        app.data = Some(crate::tui::data::Data::build(
            &events, live, NOW, app.range, "",
        ));
        app.layout = Layout::parse("A=session.list,session.details").unwrap();
        let details = SessionDetails::of(&events).unwrap();
        app.session = Some(("one".into(), Ok(details)));
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());
        let screen = |app: &App, width, height| {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| render(f, f.area(), app, NOW, &pal))
                .unwrap();
            format!("{}", terminal.backend())
        };

        // Act
        let reading = screen(&app, 70, 30);
        app.session_activity = Some((
            "one".into(),
            Ok(Activity {
                prompts: vec![prompt(NOW - 90, "fix it")],
                ..Activity::default()
            }),
        ));
        let (small, large) = (screen(&app, 70, 30), screen(&app, 120, 40));

        // Assert
        assert!(reading.contains("Reading the transcript"), "{reading}");
        let row_of = |screen: &str, text: &str| screen.lines().position(|l| l.contains(text));
        assert!(row_of(&small, "fix it") > row_of(&small, "opus"), "{small}");
        assert!(!small.contains("Context now"), "{small}");
        assert!(large.contains("Context now") && large.contains("fix it"));
    }

    #[test]
    fn a_long_pause_that_writes_the_cache_again_counts_as_a_break() {
        let at = |ts, written, read| UsageEvent {
            cache_creation_tokens: written,
            cache_read_tokens: read,
            ..event(ts, "claude-opus-5", 1.0)
        };
        let day = 24 * HOUR;
        let events = [
            at(NOW, 90_000, 0),
            at(NOW + MINUTE, 90_000, 0),
            at(NOW + day, 90_000, 0),
            at(NOW + 2 * day, 1_000, 90_000),
            at(NOW + 3 * day, 9_000, 0),
        ];

        let d = SessionDetails::of(&events).unwrap();

        assert_eq!(d.breaks.count, 1);
        assert!(d.breaks.cost_usd > 0.9 && d.breaks.cost_usd < 1.0);
        assert!((d.paid.total() - d.cost_usd).abs() < 1e-9, "{:?}", d.paid);
    }

    #[test]
    fn the_transcript_gives_the_tools_the_failures_and_the_compactions() {
        let tool = |text: &str| crate::conversation::Entry {
            at: NOW,
            speaker: Speaker::Tool,
            text: text.into(),
            image: None,
        };
        let mut marked = Marked {
            conversation: Conversation {
                agent: "Claude".into(),
                entries: vec![
                    tool("Read  a"),
                    tool("Bash  ls"),
                    tool("Bash"),
                    tool(IMAGE_LABEL),
                ],
            },
            marks: vec![
                Mark::Failed(2),
                Mark::Compacted(9),
                Mark::Context(7, 50),
                Mark::Compacted(3),
                Mark::Failed(1),
            ],
            knows_failures: true,
        };

        let known = Activity::of(&marked);
        marked.knows_failures = false;

        assert_eq!(known.tools, [("Bash".to_string(), 2), ("Read".into(), 1)]);
        assert_eq!((known.calls(), known.failed), (3, Some(3)));
        assert_eq!(
            (known.compactions, known.context),
            (vec![3, 9], vec![(7, 50)])
        );
        assert_eq!(Activity::of(&marked).failed, None);
    }

    fn wait_for(reader: &mut Reader, app: &mut App) {
        const TRIES: usize = 500;
        for _ in 0..TRIES {
            if reader.poll(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the session was never read");
    }

    #[test]
    fn the_reader_loads_the_selected_session_with_the_agents_it_called() {
        // Arrange
        let dir = crate::util::scratch_dir("session-details");
        let mut paths = Paths::from_home(&dir);
        paths.db = dir.join("usage.db");
        let db = paths.db.clone();
        let conn = crate::db::open_db(&db).unwrap();
        crate::db::upsert_usage_event(&conn, &event(NOW - 60, "claude-opus-5", 0.0)).unwrap();
        for id in ["1", "2"] {
            let call = crate::ToolInvocationEvent {
                event_id: id.into(),
                timestamp: NOW - 60,
                session_id: "one".into(),
                account: "a".into(),
                kind: ToolKind::Agent,
                name: "Explore".into(),
            };
            crate::db::insert_tool_event(&conn, &call).unwrap();
        }
        let live = crate::query::load_live(&conn, NOW, Default::default()).unwrap();
        let mut app = App::new(crate::query::Range::All);
        app.data = Some(crate::tui::data::Data::build(&[], live, NOW, app.range, ""));
        let mut reader = Reader::new(paths);

        // Act
        app.layout = Layout::parse("A=live").unwrap();
        let without_the_panel = (reader.poll(&mut app), reader.busy());
        app.layout = Layout::parse("A=live,session.details").unwrap();
        wait_for(&mut reader, &mut app);
        wait_for(&mut reader, &mut app);
        let _ = std::fs::remove_dir_all(&dir);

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
}
