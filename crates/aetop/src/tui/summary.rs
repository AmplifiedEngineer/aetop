// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The top of the screen, the same on every tab: the title row with the name,
//! the tabs and the range, and the boxes that answer how much was spent and how
//! close the limits are.

use super::app::App;
use super::budget;
use super::data::Data;
use super::fmt::{compact, fit, money, month_day, signed_percent};
use super::theme::{Ink, Palette};
use super::view::column_gap;
use crate::aggregate::date_key;
use crate::query::{clock, day_of, Range};
use aekit::tui::ratatui::layout::{Constraint, Layout, Rect};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;
use aekit::tui::widgets::{self, Panel};
use aekit::tui::PaletteExt;

/// Three lines and the border.
pub(super) const BOX_HEIGHT: u16 = 5;
const SPEND_WIDTH: u16 = 24;
const TODAY_WIDTH: u16 = 20;
/// The width from which today has a box of its own.
const TODAY_FROM: u16 = 100;
/// The columns of a box its border and padding take.
const BOX_FRAME: u16 = 4;
/// The least blank cells between the parts of the title row.
const TITLE_GAP: usize = 2;
/// The blank cells between two pieces at the right of the title row.
const PIECE_GAP: usize = 3;
const BADGE: &str = " AE ";
/// The models named in the unpriced note before it says how many more.
const NAMED_UNPRICED: usize = 2;

fn fg(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

fn cells(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

/// The name of the product, or its badge alone.
fn name(pal: &Palette, whole: bool) -> Vec<Span<'static>> {
    let badge = if pal.mono {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        fg(pal, pal.on_hi).bg(pal.color(pal.hi))
    };
    let bold = Modifier::BOLD;
    let mut spans = vec![Span::styled(BADGE, badge.add_modifier(bold))];
    if whole {
        let rest = crate::program::TITLE.trim_start_matches(BADGE.trim());
        spans.push(Span::styled(rest, fg(pal, pal.title).add_modifier(bold)));
    }
    spans
}

/// How much of each tab the title row says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabText {
    Names,
    /// The name of the selected tab and the numbers of the others.
    Selected,
}

/// The tabs with the number key of each, the selected one filled. A layout
/// with one tab has nothing to pick.
fn tabs(app: &App, pal: &Palette, text: TabText) -> Vec<Span<'static>> {
    if app.layout.tabs.len() < 2 {
        return Vec::new();
    }
    let chosen = if pal.mono {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        fg(pal, pal.sel_fg).bg(pal.color(pal.sel_bg))
    };
    let mut spans = Vec::new();
    for (i, tab) in app.layout.tabs.iter().enumerate() {
        let number = i + 1;
        let label = if text == TabText::Names || i == app.tab {
            format!(" {number} {} ", tab.name)
        } else {
            format!(" {number} ")
        };
        spans.push(if i == app.tab {
            Span::styled(label, chosen.add_modifier(Modifier::BOLD))
        } else {
            Span::styled(label, fg(pal, pal.inactive))
        });
    }
    spans
}

/// `unpriced: a, b +1`, or the message count when no model is known.
fn unpriced(d: &Data) -> String {
    if d.unpriced_models.is_empty() {
        return format!("{} unpriced", d.unpriced);
    }
    let named: Vec<&str> = d
        .unpriced_models
        .iter()
        .take(NAMED_UNPRICED)
        .map(String::as_str)
        .collect();
    let more = match d.unpriced_models.len().saturating_sub(NAMED_UNPRICED) {
        0 => String::new(),
        n => format!(" +{n}"),
    };
    format!("unpriced: {}{more}", named.join(", "))
}

/// `Dec 1 to 26`, the days of the range up to today, `None` for all time.
fn dates(d: &Data) -> Option<String> {
    let (first, past) = d.range.days(d.now)?;
    let last = (past - 1).min(day_of(d.now)).max(first);
    let (from, to) = (date_key(first), date_key(last));
    Some(if first == last {
        month_day(&from)
    } else if from[..7] == to[..7] {
        format!(
            "{} to {}",
            month_day(&from),
            to[8..].trim_start_matches('0')
        )
    } else {
        format!("{} to {}", month_day(&from), month_day(&to))
    })
}

/// One piece at the right of the title row.
struct Piece {
    /// The order in which pieces get their room, the lowest first.
    rank: u8,
    text: String,
    ink: Ink,
}

/// A piece of this rank or a lower one keeps its room before the name and the
/// tabs get theirs.
const REQUIRED_RANK: u8 = 3;
/// The most cells a filter takes, so a long one leaves room for the clock.
const FILTER_CELLS: usize = 24;
/// The most cells a machine name takes.
const NAME_CELLS: usize = 20;

/// Past this rank a piece shows only while the tabs keep the middle of the
/// row. The details window names the account and the machine too.
const RANGE_RANK: u8 = 4;

/// The pieces at the right, in the order they are drawn.
fn pieces(app: &App, pal: &Palette) -> Vec<Piece> {
    let piece = |rank, text: String, ink| Piece { rank, text, ink };
    let zone = crate::tz::current().name();
    let mut out = Vec::new();
    if !app.filter.is_empty() {
        let filter = fit(&app.filter, FILTER_CELLS);
        out.push(piece(1, format!("filter {filter}"), pal.hi));
    }
    let Some(d) = &app.data else {
        out.push(piece(0, zone.to_string(), pal.inactive));
        return out;
    };
    if d.unpriced > 0 {
        out.push(piece(3, unpriced(d), pal.warn));
    }
    out.push(piece(
        6,
        d.accounts.label(app.mask_account).to_string(),
        pal.inactive,
    ));
    let elsewhere = d.machines.key.as_deref() != Some(d.machines.local.as_str());
    let (rank, ink) = if elsewhere && d.machines.choices.len() > 1 {
        (1, pal.hi)
    } else {
        (5, pal.inactive)
    };
    out.push(piece(rank, fit(&d.machines.shown, NAME_CELLS), ink));
    out.push(piece(2, d.range.label().to_string(), pal.inactive));
    out.push(piece(4, dates(d).unwrap_or_default(), pal.inactive));
    let time = format!("{} {zone}", &clock(d.now)[..5]);
    out.push(piece(0, time, pal.inactive));
    out.retain(|p| !p.text.is_empty());
    out
}

/// The pieces that fit `room`, by rank, and the cells they take.
fn fitting(mut all: Vec<Piece>, room: usize) -> (Vec<Piece>, usize) {
    let width = |all: &[Piece]| {
        all.iter().map(|p| p.text.chars().count()).sum::<usize>()
            + PIECE_GAP * all.len().saturating_sub(1)
    };
    while width(&all) > room {
        let Some(last) = all.iter().map(|p| p.rank).max() else {
            break;
        };
        if all.len() == 1 {
            all[0].text = fit(&all[0].text, room);
            break;
        }
        all.retain(|p| p.rank != last);
    }
    let used = width(&all);
    (all, used)
}

/// The title row, laid out: each part and the column the tabs start at.
struct TitleRow {
    name: Vec<Span<'static>>,
    tabs: Vec<Span<'static>>,
    tabs_at: usize,
    right: Vec<Piece>,
    right_cells: usize,
}

/// Lays out the title row. On a narrow screen the name shrinks to its badge and
/// the tabs to numbers before the clock, the filter, the range or a missing
/// price goes. The clock names the time zone, so it is the last to go.
fn title_row(width: usize, app: &App, pal: &Palette) -> TitleRow {
    let mut kept = pieces(app, pal);
    kept.retain(|p| p.rank <= REQUIRED_RANK);
    // One blank cell stays at the end of the row.
    let required = fitting(kept, usize::MAX).1 + 1;
    let forms = [
        (true, TabText::Names),
        (false, TabText::Names),
        (true, TabText::Selected),
        (false, TabText::Selected),
    ];
    let left = |(whole, text): (bool, TabText)| {
        cells(&name(pal, whole)) + TITLE_GAP + cells(&tabs(app, pal, text)) + TITLE_GAP
    };
    let form = forms
        .into_iter()
        .find(|f| left(*f) + required <= width)
        .unwrap_or(forms[3]);
    let (name, tabs) = (name(pal, form.0), tabs(app, pal, form.1));
    let tab_cells = cells(&tabs);
    let room = width.saturating_sub(left(form) + 1);
    let centered = (width.saturating_sub(tab_cells) / 2).saturating_sub(TITLE_GAP + 1);
    let mut wanted = pieces(app, pal);
    if fitting(pieces(app, pal), usize::MAX).1 > centered {
        wanted.retain(|p| p.rank <= RANGE_RANK);
    }
    let (right, right_cells) = fitting(wanted, room);

    // The tabs sit in the middle of the row unless a neighbour needs the cells.
    let first = cells(&name) + TITLE_GAP;
    let last = width.saturating_sub(right_cells + 1 + TITLE_GAP + tab_cells);
    let tabs_at = (width.saturating_sub(tab_cells) / 2).min(last).max(first);
    TitleRow {
        name,
        tabs,
        tabs_at,
        right,
        right_cells,
    }
}

/// The tab drawn at column `x` of the title row on `area`.
pub(super) fn tab_at(app: &App, area: Rect, x: u16) -> Option<usize> {
    let pal = app.theme.palette(app.depth);
    let row = title_row(usize::from(area.width), app, &pal);
    let mut left = usize::from(x.checked_sub(area.x)?).checked_sub(row.tabs_at)?;
    row.tabs.iter().position(|tab| {
        let inside = left < tab.width();
        left = left.saturating_sub(tab.width());
        inside
    })
}

pub(super) fn title(screen: &mut Frame, area: Rect, app: &App, pal: &Palette) {
    let width = usize::from(area.width);
    let row = title_row(width, app, pal);
    let before = row.tabs_at.saturating_sub(cells(&row.name));
    let used = row.tabs_at + cells(&row.tabs) + row.right_cells + 1;
    let mut spans = row.name;
    spans.push(Span::raw(" ".repeat(before)));
    spans.extend(row.tabs);
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    for (i, piece) in row.right.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" ".repeat(PIECE_GAP)));
        }
        spans.push(Span::styled(piece.text, fg(pal, piece.ink)));
    }
    screen.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn bold(text: String) -> Line<'static> {
    Line::styled(text, Style::default().add_modifier(Modifier::BOLD))
}

/// What the range cost, per day, and against the period before it. A `~` says
/// that part of the cost is an estimate.
fn spend_lines(d: &Data, pal: &Palette, width: usize) -> Vec<Line<'static>> {
    let cost = d.totals.cost_usd;
    let mark = if d.totals.estimate_label().is_some() {
        "~"
    } else {
        ""
    };
    let days = d.series.iter().filter(|p| p.day <= day_of(d.now)).count();
    // One day has no average to show.
    let second = if d.range == Range::Today || days < 2 {
        format!("{} messages", d.totals.messages)
    } else {
        format!("{} a day", money(cost / days as f64))
    };
    let third = match &d.comparison {
        Some(c) => {
            let label = c.period.previous_label();
            let change = c.cost();
            let percent = signed_percent(change.percent, c.current.cost_usd > 0.0);
            let ink = match change.amount {
                a if a > 0.0 => pal.warn,
                a if a < 0.0 => pal.live,
                _ => pal.inactive,
            };
            let percent = Span::styled(percent, fg(pal, ink));
            let quiet = |text: String| Span::styled(text, fg(pal, pal.inactive));
            let before = quiet(format!("{label} {} ", money(c.previous.cost_usd)));
            // The change matters more than the figure it is measured from.
            let long = Line::from(vec![before, percent.clone()]);
            if long.width() <= width {
                long
            } else {
                Line::from(vec![percent, quiet(format!(" vs {label}"))])
            }
        }
        None => Line::from(widgets::dim(
            pal,
            format!("{} tokens", compact(d.totals.tokens())),
        )),
    };
    vec![
        bold(format!("{mark}{}", money(cost))),
        Line::raw(second),
        third,
    ]
}

fn today_lines(d: &Data, pal: &Palette) -> Vec<Line<'static>> {
    let today = &d.live.today;
    vec![
        bold(money(today.cost_usd)),
        Line::raw(format!("{} messages", today.messages)),
        Line::from(widgets::dim(
            pal,
            format!("{} tokens", compact(today.tokens)),
        )),
    ]
}

/// The boxes under the title row: the spend of the range, today on a wide
/// screen, and the most pressing limits in what is left.
pub(super) fn boxes(screen: &mut Frame, area: Rect, app: &App, pal: &Palette) {
    let mut draw = |area: Rect, title: &str, note: Option<String>, lines: Vec<Line<'static>>| {
        let panel = Panel::quiet(title);
        let mut block = panel.block(pal, area);
        if let Some(note) = note.filter(|n| n.chars().count() <= panel.note_room(area)) {
            block = block.title(Panel::key_note(pal, "i", &note).right_aligned());
        }
        screen.render_widget(Paragraph::new(lines).block(block), area);
    };
    let Some(d) = &app.data else {
        let line = match &app.error {
            Some(e) => Line::styled(e.clone(), fg(pal, pal.error)),
            None => Line::raw("Reading usage..."),
        };
        return draw(area, "Spend", None, vec![line]);
    };
    let with_today = area.width >= TODAY_FROM;
    let shown = &d.limits.limits[..d.limits.limits.len().min(budget::MAX_BOXES)];
    let mut widths = vec![Constraint::Length(SPEND_WIDTH)];
    if with_today {
        widths.push(Constraint::Length(TODAY_WIDTH));
    }
    widths.extend(std::iter::repeat_n(Constraint::Fill(1), shown.len().max(1)));
    let places = Layout::horizontal(widths)
        .spacing(column_gap(area.width))
        .split(area);
    let mut places = places.iter().copied();
    let inner = |r: Rect| usize::from(r.width.saturating_sub(BOX_FRAME));
    if let Some(at) = places.next() {
        draw(at, "Spend", None, spend_lines(d, pal, inner(at)));
    }
    if let Some(at) = with_today.then(|| places.next()).flatten() {
        draw(at, "Today", None, today_lines(d, pal));
    }
    let more = budget::left_out(d, pal);
    if shown.is_empty() {
        if let Some(at) = places.next() {
            draw(at, "Limits", more, no_limit_lines(pal, inner(at)));
        }
        return;
    }
    for (i, (limit, at)) in shown.iter().zip(places).enumerate() {
        let note = more.clone().filter(|_| i + 1 == shown.len());
        let lines = budget::box_lines(d, pal, app.icon, limit, inner(at));
        draw(at, budget::box_title(limit), note, lines);
    }
}

fn no_limit_lines(pal: &Palette, width: usize) -> Vec<Line<'static>> {
    let key = fg(pal, pal.hi).add_modifier(Modifier::BOLD);
    let mut hint = widgets::dim(pal, "press ");
    hint.push(Span::styled("b", key));
    hint.extend(widgets::dim(pal, " to set a monthly budget"));
    vec![
        Line::raw(fit("No plan limit is known", width)),
        Line::from(hint),
    ]
}
