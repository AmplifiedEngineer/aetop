// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Insights panels: what could be saved, the costliest prompts and
//! sessions, and the tools that fail.

use super::app::App;
use super::data::Data;
use super::fmt::{fit, money, percent};
use super::panels::{
    col, cost_cell, empty, fg, framed, head, num, table, METER, METER_THIN, SORTED,
};
use super::session_details::day_and_time;
use super::session_insights::wrapped;
use super::sort::{top_prompt_rows, top_session_rows, Panel, Sort};
use super::theme::Palette;
use super::view::visible_rows;
use crate::insights::LARGE_CONTEXT;
use crate::overview::{Cause, Overview};
use aekit::tui::ratatui::layout::{Constraint, Rect};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::{Block, Cell, Paragraph, Row, Table};
use aekit::tui::ratatui::Frame;
use aekit::tui::widgets;

const READING: &str = "Reading the sessions...";
const NO_HISTORY: &str =
    "aetop keeps no conversations. To keep them for 30 days, run: aetop config set history.days 30";
/// The columns of a day with its time.
const WHEN: u16 = 12;
/// The columns of a cost.
const COST: u16 = 9;
/// The rows the advice on a cause can take.
const ADVICE_ROWS: usize = 3;

fn block(area: Rect, title: &str, data: &Data, focused: bool, pal: &Palette) -> Block<'static> {
    let notes = [data.range.label().to_string(), "this machine".to_string()];
    let notes = notes.map(|note| widgets::dim(pal, note)).to_vec();
    framed(pal, area, title, notes, focused)
}

/// The overview, or the line that says why there is none.
fn ready(app: &App) -> Result<&Overview, &str> {
    match &app.overview {
        Some(Ok(overview)) => Ok(overview),
        Some(Err(why)) => Err(why),
        None => Err(READING),
    }
}

/// `n` with the word for one or for many.
fn counted(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// One cause: its name and cost, its share of what could be saved, and what
/// to do about it.
fn cause_lines(
    name: &str,
    cause: &Cause,
    of: f64,
    advice: &str,
    width: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    let amount = money(cause.usd);
    let gap = width.saturating_sub(name.chars().count() + amount.chars().count());
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let share = if of > 0.0 { cause.usd / of } else { 0.0 };
    let on = ((share * width as f64).round() as usize).min(width);
    let mut out = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled(name.to_string(), bold),
            Span::raw(" ".repeat(gap)),
            Span::styled(amount, bold),
        ]),
        Line::from(vec![
            Span::styled(METER.repeat(on), fg(pal, pal.hi)),
            Span::styled(METER_THIN.repeat(width - on), fg(pal, pal.track)),
        ]),
    ];
    let rows = wrapped(advice, width, ADVICE_ROWS);
    out.extend(
        rows.into_iter()
            .map(|row| Line::from(widgets::dim(pal, row))),
    );
    out
}

pub(super) fn savings(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let block = block(area, "Could save", data, false, pal);
    let overview = match ready(app) {
        Ok(overview) => overview,
        Err(why) => return empty(frame, area, pal, block, why),
    };
    let avoidable = overview.avoidable_usd();
    if avoidable <= 0.0 {
        let text = "No long pause and no large context added to the cost in this range.";
        return empty(frame, area, pal, block, text);
    }
    let inner = block.inner(area);
    let width = usize::from(inner.width);
    let live = fg(pal, pal.live).add_modifier(Modifier::BOLD);
    let share = percent(avoidable / overview.cost_usd);
    let mut total = vec![Span::styled(money(avoidable), live)];
    total.extend(widgets::dim(
        pal,
        format!(" of {}, {share}", money(overview.cost_usd)),
    ));
    let mut lines = vec![Line::from(total)];
    let (pauses, large) = (&overview.pauses, &overview.large_context);
    let after_pauses = format!(
        "{} of an hour or more in {}. Start a new session when you come back.",
        counted(pauses.times, "pause"),
        counted(pauses.sessions, "session"),
    );
    let when_large = format!(
        "{} over {}K tokens in {}. Compact earlier, or start a new session.",
        counted(large.times, "message"),
        LARGE_CONTEXT / 1_000,
        counted(large.sessions, "session"),
    );
    let mut causes = [
        ("Long pauses", pauses, after_pauses),
        ("Large context", large, when_large),
    ];
    causes.sort_by(|a, b| b.1.usd.total_cmp(&a.1.usd));
    for (name, cause, advice) in causes.iter().filter(|(_, cause, _)| cause.times > 0) {
        lines.extend(cause_lines(name, cause, avoidable, advice, width, pal));
    }
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

pub(super) fn prompts(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let focused = app.focus == Panel::TopPrompts;
    let block = block(area, "Costliest prompts", data, focused, pal);
    let rows = match ready(app) {
        Err(why) => return empty(frame, area, pal, block, why),
        Ok(o) if !o.keeps_history => return empty(frame, area, pal, block, NO_HISTORY),
        Ok(o) => top_prompt_rows(&o.prompts, app.sort(Panel::TopPrompts)),
    };
    if rows.is_empty() {
        return empty(frame, area, pal, block, "No prompts in this range.");
    }
    let cols = [
        col("when", Constraint::Length(WHEN), 0),
        col("project", Constraint::Length(16), 64),
        col("prompt", Constraint::Fill(1), 0),
        col(">msgs", Constraint::Length(5), 72),
        col(">cost", Constraint::Length(COST), 0),
    ];
    let quiet = fg(pal, pal.inactive);
    table(
        frame,
        area,
        app,
        pal,
        Panel::TopPrompts,
        focused,
        block,
        &cols,
        SORTED,
        |w| {
            rows.iter()
                .map(|p| {
                    vec![
                        Cell::from(day_and_time(p.at)).style(quiet),
                        Cell::from(fit(&p.repo, w[1])).style(quiet),
                        Cell::from(fit(&p.text, w[2])),
                        num(p.messages.to_string()).style(quiet),
                        cost_cell(p.cost_usd),
                    ]
                })
                .collect()
        },
    );
}

pub(super) fn sessions(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let focused = app.focus == Panel::TopSessions;
    let block = block(area, "Costliest sessions", data, focused, pal);
    let rows = match ready(app) {
        Err(why) => return empty(frame, area, pal, block, why),
        Ok(o) => top_session_rows(&o.sessions, app.sort(Panel::TopSessions)),
    };
    if rows.is_empty() {
        return empty(frame, area, pal, block, "No sessions in this range.");
    }
    let cols = [
        col("last", Constraint::Length(WHEN), 0),
        col("project", Constraint::Fill(1), 0),
        col("what helps", Constraint::Fill(2), 72),
        col(">could save", Constraint::Length(11), 44),
        col(">cost", Constraint::Length(COST), 0),
    ];
    let quiet = fg(pal, pal.inactive);
    table(
        frame,
        area,
        app,
        pal,
        Panel::TopSessions,
        focused,
        block,
        &cols,
        SORTED,
        |w| {
            rows.iter()
                .map(|s| {
                    let saving = if s.avoidable_usd > 0.0 {
                        num(money(s.avoidable_usd)).style(fg(pal, pal.live))
                    } else {
                        num("-").style(quiet)
                    };
                    vec![
                        Cell::from(day_and_time(s.last)).style(quiet),
                        Cell::from(fit(&s.repo, w[1])),
                        Cell::from(fit(s.tip.as_deref().unwrap_or(""), w[2])).style(quiet),
                        saving,
                        cost_cell(s.cost_usd),
                    ]
                })
                .collect()
        },
    );
}

pub(super) fn failed_tools(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let block = block(area, "Failed tool calls", data, false, pal);
    let tools = match ready(app) {
        Err(why) => return empty(frame, area, pal, block, why),
        Ok(o) if !o.keeps_history => return empty(frame, area, pal, block, NO_HISTORY),
        Ok(o) => &o.tools,
    };
    if tools.is_empty() {
        let text = "No failed tool call in this range. Codex does not record them.";
        return empty(frame, area, pal, block, text);
    }
    let cols = [
        col("tool", Constraint::Fill(1), 0),
        col(">calls", Constraint::Length(6), 42),
        col(">failed", Constraint::Length(6), 0),
        col(">rate", Constraint::Length(5), 0),
        col(">in a row", Constraint::Length(8), 34),
    ];
    let inner = block.inner(area).width;
    let keep = cols.each_ref().map(|c| inner >= c.min_inner);
    let kept = |i: &usize| keep[*i];
    let widths = (0..cols.len()).filter(kept).map(|i| cols[i].width);
    let quiet = fg(pal, pal.inactive);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let rows = tools.iter().take(visible_rows(area)).map(|t| {
        let mut cells = vec![
            Cell::from(t.tool.clone()),
            num(t.calls.to_string()).style(quiet),
            num(t.failed.to_string()).style(bold),
            num(percent(t.failed as f64 / t.calls as f64)).style(quiet),
            num(t.in_a_row.to_string()).style(quiet),
        ];
        let mut i = 0..cols.len();
        cells.retain(|_| i.next().is_some_and(|i| keep[i]));
        Row::new(cells)
    });
    let header = head(pal, &cols, &keep, Sort::new(0, false), false);
    frame.render_widget(Table::new(rows, widths).header(header).block(block), area);
}
