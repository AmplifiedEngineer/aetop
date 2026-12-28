// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Session details panel: the figures of the session selected in the Live
//! sessions or the Sessions panel, over its whole life and not only the range.
//! The read runs on a thread of its own, so moving through the sessions never
//! waits on the store.

use super::app::App;
use super::fmt::{compact, fit, money, month_day, percent};
use super::frame;
use super::panels::{age, short_model, METER, METER_THIN};
use super::theme::{Ink, Palette};
use crate::aggregate::date_key;
use crate::query::{clock, day_of, short_id};
use crate::util::store::Connection;
use crate::UsageEvent;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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
        })
    }

    /// The share of the prompt tokens that came from the cache, 0 to 1.
    fn cache_hit(&self) -> f64 {
        let prompt = self.input_tokens + self.cache_write_tokens + self.cache_read_tokens;
        self.cache_read_tokens as f64 / prompt.max(1) as f64
    }
}

/// A session with what was read for it, or why nothing was.
pub type Loaded = (String, Result<SessionDetails, String>);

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

/// Reads the selected session, one read at a time.
pub(super) struct Reader {
    db: PathBuf,
    asked: Option<Wanted>,
    reply: Option<Receiver<Loaded>>,
}

impl Reader {
    pub(super) fn new(db: PathBuf) -> Reader {
        Reader {
            db,
            asked: None,
            reply: None,
        }
    }

    /// Whether a read is on its way.
    pub(super) fn busy(&self) -> bool {
        self.reply.is_some()
    }

    /// Puts a finished read on `app` and starts the next one when the screen
    /// shows another session or newer data. True when `app` changed.
    pub(super) fn poll(&mut self, app: &mut App) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.reply {
            match rx.try_recv() {
                Ok(loaded) => {
                    app.session = Some(loaded);
                    self.reply = None;
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => self.reply = None,
                Err(TryRecvError::Empty) => return false,
            }
        }
        let Some(wanted) = wanted(app) else {
            return changed;
        };
        if self.asked.as_ref() != Some(&wanted) {
            self.asked = Some(wanted.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let db = self.db.clone();
            std::thread::spawn(move || {
                let details = read(&db, &wanted);
                let _ = tx.send((wanted.id, details));
            });
            self.reply = Some(rx);
        }
        changed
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
fn span(seconds: i64) -> String {
    let s = seconds.max(0);
    match s {
        _ if s >= DAY => format!("{}d {}h", s / DAY, s % DAY / HOUR),
        _ if s >= HOUR => format!("{}h {}m", s / HOUR, s % HOUR / MINUTE),
        _ => format!("{}m", s / MINUTE),
    }
}

fn day_and_time(ts: i64) -> String {
    format!("{} {}", month_day(&date_key(day_of(ts))), &clock(ts)[..5])
}

/// `a 12, b 3, 4 more`, as many as fit `width`.
fn listed(calls: &[(String, u64)], width: usize) -> String {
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
    let text = match (&id, loaded) {
        (_, Some(Ok(d))) => lines(d, now, inner.width.into(), inner.height.into(), pal),
        (_, Some(Err(why))) => vec![Line::from(frame::dim(pal, why.clone()))],
        (Some(_), None) => vec![Line::from(frame::dim(pal, "Reading the session..."))],
        (None, None) => vec![Line::from(frame::dim(pal, "No session to show."))],
    };
    let text = Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: false });
    screen.render_widget(text.block(block), area);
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
        let db = dir.join("usage.db");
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
        let mut reader = Reader::new(db);

        // Act
        app.layout = Layout::parse("A=live").unwrap();
        let without_the_panel = (reader.poll(&mut app), reader.busy());
        app.layout = Layout::parse("A=live,session.details").unwrap();
        wait_for(&mut reader, &mut app);
        let _ = std::fs::remove_dir_all(&dir);

        // Assert
        assert_eq!(without_the_panel, (false, false));
        assert!(
            !reader.poll(&mut app) && !reader.busy(),
            "one read is enough"
        );
        let (id, details) = app.session.unwrap();
        let details = details.unwrap();
        assert_eq!((id.as_str(), details.messages), ("one", 1));
        assert_eq!(details.agents, [("Explore".to_string(), 2)]);
        assert!(details.skills.is_empty());
    }
}
