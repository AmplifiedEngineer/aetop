// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Draws the app into a ratatui frame. Pure over `App`, so a `TestBackend`
//! renders it to a buffer for snapshot tests. This file is the layout, the
//! header and the footer; `panels` draws each panel.

use super::app::App;
use super::budget;
use super::burnup;
use super::data::Data;
use super::editor_view;
use super::fmt::{compact, fit, money, signed_compact, signed_count, signed_money, signed_percent};
use super::icon::Cue;
use super::keys::{self, HelpLine, Hint};
use super::layout::{auto_rows, PanelId};
use super::notice::{self, Notice};
use super::overview_panels;
use super::panels;
use super::preview;
use super::session_details;
use super::summary;
use super::theme::{Palette, PaletteExt};
use crate::aggregate::date_key;
use crate::period::{elapsed_text, Comparison, Span as TimeSpan};
use crate::query::{clock, day_of, Range};
use crate::telemetry_status::Mode;
use aetop_sync::sync_cmd::LastRun;
use aekit::tui::ratatui::layout::{Constraint, Layout, Rect};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;

/// Smallest screen the layout fits.
pub const MIN_WIDTH: u16 = 80;
pub const MIN_HEIGHT: u16 = 24;

/// The height from which blank rows part the bands of the screen.
const TALL_HEIGHT: u16 = 36;
/// The width from which a blank column parts two panels.
const SPACED_WIDTH: u16 = 100;
/// The width a row of three panels needs. A narrower screen wraps the row.
const TRIPLE_WIDTH: u16 = 120;
/// The panels of a wrapped row.
const WRAPPED_ROW: usize = 2;
const TITLE_HEIGHT: u16 = 1;
const FOOTER_HEIGHT: u16 = 1;

/// The blank rows between two bands of a screen `height` rows tall.
fn row_gap(height: u16) -> u16 {
    u16::from(height >= TALL_HEIGHT)
}

/// The blank columns between two boxes of a screen `width` columns wide.
pub(super) fn column_gap(width: u16) -> u16 {
    u16::from(width >= SPACED_WIDTH)
}

/// Where the parts of one tab go.
#[derive(Debug, PartialEq, Eq)]
pub struct Placed {
    /// The name, the tabs and the range.
    pub title: Rect,
    /// The boxes of totals and limits.
    pub boxes: Rect,
    /// All the room of the panels.
    pub body: Rect,
    /// Each panel of the tab with its place.
    pub panels: Vec<(PanelId, Rect)>,
    /// What a short body left out, `None` when every panel has its place.
    pub hidden: Option<Hidden>,
    pub footer: Rect,
}

/// The panels of a tab a body too short for its rows does not draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden {
    pub count: usize,
    /// The screen height at which every panel of the grid fits.
    pub needs_height: u16,
}

/// One row of panels: the columns each takes, and the weight of its height.
struct Band {
    spans: Vec<usize>,
    height: u16,
}

/// Splits `body` into bands, each band into equal columns, and joins the columns
/// of a panel that takes more than one, with the gap between them.
fn tile(body: Rect, bands: &[Band], columns: u16, rows: u16) -> Vec<Rect> {
    Layout::vertical(bands.iter().map(|b| Constraint::Fill(b.height)))
        .spacing(rows)
        .split(body)
        .iter()
        .zip(bands)
        .flat_map(|(area, band)| {
            let count = band.spans.iter().sum();
            let cells = Layout::horizontal(vec![Constraint::Fill(1); count])
                .spacing(columns)
                .split(*area);
            let mut next = cells.iter();
            band.spans
                .iter()
                .filter_map(|n| next.by_ref().take(*n).copied().reduce(Rect::union))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The row heights of five and six panels of an automatic tab.
const WEIGHTS_FIVE_SIX: [u16; 3] = [40, 26, 34];

/// The least height of a row of panels.
const MIN_ROW_HEIGHT: u16 = 5;

/// The body height `rows` rows of panels need.
fn rows_height(rows: usize, gap: u16) -> u16 {
    let rows = u16::try_from(rows).unwrap_or(u16::MAX);
    rows.saturating_mul(MIN_ROW_HEIGHT)
        .saturating_add(rows.saturating_sub(1).saturating_mul(gap))
}

/// The panel count of each row once the panels with no cell in the body, which
/// are the retired projection word, are taken out. A row that held only such a
/// panel disappears. The filter is `has_cell`, so any future panel without a
/// cell drops out the same way. A row of three wraps on a screen too narrow
/// for it.
fn body_rows(ids: &[PanelId], rows: &[u8], width: u16) -> Vec<usize> {
    let mut ids = ids.iter();
    rows.iter()
        .map(|n| {
            ids.by_ref()
                .take(usize::from(*n))
                .filter(|id| id.has_cell())
                .count()
        })
        .flat_map(|n| {
            let most = if width < TRIPLE_WIDTH { WRAPPED_ROW } else { n };
            (0..n)
                .step_by(most.max(1))
                .map(move |from| most.min(n - from))
        })
        .collect()
}

/// The rows of the automatic grid that fit `body`: one panel fills the body,
/// two stack, three make a pair over a wide panel, four make two pairs, and
/// five to eight make rows of two with the last row wide when the count is
/// odd. Two stack at every width because a tab of two holds tables that want
/// the whole width. Rows are never shorter than `MIN_ROW_HEIGHT`, so a short
/// body keeps only the rows that fit.
fn grid(body: Rect, n: usize, gap: u16) -> Vec<(usize, u16)> {
    let full = auto_rows(n);
    let fit = (1..=full.len())
        .rev()
        .find(|rows| rows_height(*rows, gap) <= body.height)
        .unwrap_or(1);
    let rows = &full[..full.len().min(fit)];
    let weighted = rows.len() == full.len() && matches!(n, 5 | 6);
    rows.iter()
        .enumerate()
        .map(|(i, cols)| {
            let weight = if weighted { WEIGHTS_FIVE_SIX[i] } else { 1 };
            (usize::from(*cols), weight)
        })
        .collect()
}

/// The rows of the screen that are not the body, with the blank ones.
fn chrome_height(height: u16) -> u16 {
    TITLE_HEIGHT + summary::BOX_HEIGHT + FOOTER_HEIGHT + 3 * row_gap(height)
}

/// Places the title, the boxes, the panels of a tab and the footer on `area`.
/// `rows` is the size of each row of an arranged tab, and `wide` its panels of
/// two columns; `None`, or a body too short for the rows, gives the automatic grid, which
/// leaves out the rows that do not fit and reports them in `hidden`.
pub fn place(area: Rect, ids: &[PanelId], rows: Option<&[u8]>, wide: &[PanelId]) -> Placed {
    let gap = row_gap(area.height);
    let [title, _, boxes, _, body, _, footer] = Layout::vertical([
        Constraint::Length(TITLE_HEIGHT),
        Constraint::Length(gap),
        Constraint::Length(summary::BOX_HEIGHT),
        Constraint::Length(gap),
        Constraint::Min(1),
        Constraint::Length(gap),
        Constraint::Length(FOOTER_HEIGHT),
    ])
    .areas(area);
    let shown: Vec<PanelId> = ids.iter().copied().filter(|id| id.has_cell()).collect();
    let arranged = rows
        .map(|r| body_rows(ids, r, area.width))
        .filter(|r| {
            !r.is_empty()
                && r.iter().sum::<usize>() == shown.len()
                && body.height >= rows_height(r.len(), gap)
        })
        .map(|r| r.into_iter().map(|n| (n, 1)).collect::<Vec<_>>());
    let counts = arranged.unwrap_or_else(|| grid(body, shown.len(), gap));
    let mut next = shown.iter();
    let bands: Vec<Band> = counts
        .iter()
        .map(|(n, height)| {
            let row: Vec<&PanelId> = next.by_ref().take(*n).collect();
            // Two thirds of a narrow screen leave too little beside them.
            let thirds = *n == 2 && area.width >= TRIPLE_WIDTH;
            let two = |id: &&PanelId| thirds && wide.contains(id);
            Band {
                spans: row.iter().map(|id| 1 + usize::from(two(id))).collect(),
                height: *height,
            }
        })
        .collect();
    let rects = tile(body, &bands, column_gap(area.width), gap);
    let left_out = shown.len().saturating_sub(rects.len());
    let hidden = (left_out > 0).then(|| {
        let rows = auto_rows(shown.len()).len();
        let fits = |h: &u16| h.saturating_sub(chrome_height(*h)) >= rows_height(rows, row_gap(*h));
        Hidden {
            count: left_out,
            needs_height: (area.height..u16::MAX).find(fits).unwrap_or(u16::MAX),
        }
    });
    let panels = shown.iter().copied().zip(rects).collect();
    Placed {
        title,
        boxes,
        body,
        panels,
        hidden,
        footer,
    }
}

/// The tab without the Conversation panel in a row of three that is too narrow
/// for it, where a third row would squeeze the two other panels.
fn without_preview(ids: &[PanelId], rows: &[u8], width: u16) -> (Vec<PanelId>, Vec<u8>) {
    let mut rest = ids.iter();
    let mut kept = Vec::new();
    let rows = rows
        .iter()
        .map(|n| {
            let mut row: Vec<PanelId> = rest.by_ref().take(usize::from(*n)).copied().collect();
            if width < TRIPLE_WIDTH && row.len() > WRAPPED_ROW {
                row.retain(|id| *id != PanelId::Conversation);
            }
            let left = u8::try_from(row.len()).unwrap_or(*n);
            kept.extend(row);
            left
        })
        .collect();
    kept.extend(rest);
    (kept, rows)
}

/// The places of the tab on the screen. The layout editor shows every panel.
pub fn placed(area: Rect, app: &App) -> Placed {
    match app.tab_rows() {
        Some(rows) if app.editor.is_none() => {
            let (ids, rows) = without_preview(app.tab_ids(), rows, area.width);
            place(area, &ids, Some(&rows), app.tab_wide())
        }
        rows => place(area, app.tab_ids(), rows, app.tab_wide()),
    }
}

/// The place of one panel of a tab on `area`, `None` when the tab lacks it.
#[cfg(test)]
pub fn panel_rect(
    area: Rect,
    ids: &[PanelId],
    rows: Option<&[u8]>,
    wide: &[PanelId],
    id: PanelId,
) -> Option<Rect> {
    place(area, ids, rows, wide)
        .panels
        .into_iter()
        .find(|(p, _)| *p == id)
        .map(|(_, r)| r)
}

/// Table rows that fit in a panel: its height less two borders and the header.
pub fn visible_rows(area: Rect) -> usize {
    usize::from(area.height.saturating_sub(3))
}

/// The first row drawn so the selected one is the last one in view at most.
pub fn window_start(selected: usize, visible: usize) -> usize {
    (selected + 1).saturating_sub(visible)
}

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let pal = app.theme.palette(app.depth);
    // The ground first: widgets below only set what they color.
    let base = Style::default().fg(pal.color(pal.fg)).bg(pal.color(pal.bg));
    frame.buffer_mut().set_style(area, base);
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let msg = format!(
            "Terminal too small: need {MIN_WIDTH}x{MIN_HEIGHT}, have {}x{}",
            area.width, area.height
        );
        frame.render_widget(Paragraph::new(msg), area);
        return;
    }
    let p = placed(area, app);
    summary::title(frame, p.title, app, &pal);
    match &app.editor {
        Some(ed) => editor_view::controls(frame, p.boxes, ed, &pal, app.icon),
        None => summary::boxes(frame, p.boxes, app, &pal),
    }
    let body = p.body;
    let dots = burnup::braille_ok(app.icon, pal.mono, app.dots_off);
    match (&app.data, notice::body(app)) {
        _ if app.layout.tabs.is_empty() => render_no_tabs(frame, body, app.editor.is_some()),
        (Some(data), None) => {
            for (id, rect) in &p.panels {
                match id {
                    PanelId::Spend
                    | PanelId::SpendTotal
                    | PanelId::SpendModel
                    | PanelId::SpendDaily => panels::spend(frame, *rect, app, data, &pal, *id),
                    PanelId::Tokens => panels::tokens(frame, *rect, app, data, &pal),
                    PanelId::Models => panels::models(frame, *rect, app, data, &pal),
                    PanelId::Breakdown
                    | PanelId::BreakdownProjects
                    | PanelId::BreakdownAgents
                    | PanelId::BreakdownSkills
                    | PanelId::BreakdownTools
                    | PanelId::BreakdownHealth => {
                        panels::projects(frame, *rect, app, data, &pal, *id)
                    }
                    PanelId::Live => panels::live(frame, *rect, app, data, &pal),
                    PanelId::Sessions => panels::sessions(frame, *rect, app, data, &pal),
                    PanelId::Hourly => panels::hourly(frame, *rect, data, &pal),
                    PanelId::Burnup => burnup::render(frame, *rect, data, &pal, dots),
                    PanelId::SessionList => panels::session_list(frame, *rect, app, data, &pal),
                    PanelId::Session => session_details::render(frame, *rect, app, data.now, &pal),
                    PanelId::Conversation => preview::render(frame, *rect, app, &pal),
                    PanelId::Savings => overview_panels::savings(frame, *rect, app, data, &pal),
                    PanelId::TopPrompts => overview_panels::prompts(frame, *rect, app, data, &pal),
                    PanelId::FailedTools => {
                        overview_panels::failed_tools(frame, *rect, app, data, &pal)
                    }
                    PanelId::TopSessions => {
                        overview_panels::sessions(frame, *rect, app, data, &pal)
                    }
                    PanelId::Projection => {}
                }
            }
        }
        _ if app.editor.is_some() => editor_view::placeholders(frame, &p.panels, &pal),
        (_, Some(n)) => render_notice(frame, body, &n, &pal),
        (None, None) => {}
    }
    if let (Some(_), Some(n)) = (&app.data, notice::banner(app)) {
        let height = (n.lines.len() as u16 + 2).min(body.height);
        render_notice(
            frame,
            Rect::new(body.x, body.y, body.width, height),
            &n,
            &pal,
        );
    }
    let last = match &app.editor {
        Some(ed) => {
            editor_view::marks(frame, &p.panels, ed, &pal);
            match app.note {
                Some(_) => footer(app, &pal, area.width, p.hidden),
                None => editor_view::footer(&pal, area.width, p.hidden),
            }
        }
        None => footer(app, &pal, area.width, p.hidden),
    };
    frame.render_widget(Paragraph::new(last), p.footer);
    if let Some(scroll) = app.help {
        render_help(frame, area, scroll, &pal);
    }
    if app.details {
        render_details(frame, area, app, &pal);
    }
    if let Some(popup) = &app.budget_popup {
        super::budget_popup::render(frame, area, popup, &pal);
    }
    if app.reset_popup {
        super::reset_popup::render(frame, area, &pal);
    }
}

/// How to get a tab back, in the middle of a screen that has none.
fn render_no_tabs(frame: &mut Frame, area: Rect, editing: bool) {
    let tips = if editing {
        [
            "Press n to add a tab.",
            "Press R to restore the default tabs.",
        ]
    } else {
        [
            "Press e, then n to add a tab.",
            "Press e, then R to restore the default tabs.",
        ]
    };
    let mut lines = vec![
        Line::styled("No tabs", Style::default().add_modifier(Modifier::BOLD)),
        Line::raw(""),
    ];
    lines.extend(tips.map(Line::raw));
    let height = (lines.len() as u16).min(area.height);
    let middle = Rect::new(
        area.x,
        area.y + (area.height - height) / 2,
        area.width,
        height,
    );
    frame.render_widget(
        Paragraph::new(lines).alignment(aekit::tui::ratatui::layout::Alignment::Center),
        middle,
    );
}

/// The width of one column of the help window.
const HELP_COLUMN: u16 = 62;
/// The blank columns between two columns of help.
const HELP_GAP: u16 = 3;
/// The cells of a key in the help window.
const HELP_KEY: usize = 10;

/// The help in the columns `area` has room for: one that scrolls, or two that
/// part between two groups where they are the most even.
fn help_columns(area: Rect) -> Vec<Vec<HelpLine>> {
    let mut lines = keys::help_lines();
    if area.width < 2 * HELP_COLUMN + HELP_GAP + super::frame::WINDOW_COLUMNS {
        return vec![lines];
    }
    let half = lines.len() / 2;
    let split = (0..lines.len())
        .filter(|i| lines[*i] == HelpLine::Blank)
        .min_by_key(|i| i.abs_diff(half));
    let Some(split) = split else {
        return vec![lines];
    };
    let mut second = lines.split_off(split);
    second.remove(0);
    vec![lines, second]
}

/// The lines of help the window shows at once on `area`, and all it has.
pub fn help_rows(area: Rect) -> (usize, usize) {
    let all = help_columns(area).iter().map(Vec::len).max().unwrap_or(0);
    let page = super::frame::window_rows(area, all as u16);
    (usize::from(page), all)
}

fn help_line(line: HelpLine, pal: &Palette) -> Line<'static> {
    let key = Style::default()
        .fg(pal.color(pal.hi))
        .add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(pal.color(pal.inactive));
    match line {
        HelpLine::Blank => Line::raw(""),
        HelpLine::Heading(h) => Line::styled(h, Style::default().add_modifier(Modifier::BOLD)),
        HelpLine::Key {
            shown,
            text,
            panels,
        } => {
            let mut spans = vec![
                Span::styled(format!("{shown:<HELP_KEY$} "), key),
                Span::raw(text),
            ];
            // A key that works everywhere needs no list of panels.
            if panels != keys::ALL_PANELS {
                spans.push(Span::styled(format!("  {panels}"), dim));
            }
            Line::from(spans)
        }
    }
}

/// The help window over the panels. It scrolls when the screen is shorter than
/// the text.
fn render_help(frame: &mut Frame, area: Rect, scroll: usize, pal: &Palette) {
    let columns = help_columns(area);
    let (page, all) = help_rows(area);
    let count = columns.len() as u16;
    let scrolls = [("j/k", "scroll"), ("any other key", "closes")];
    let window = super::frame::Window {
        title: "Help",
        ink: pal.hi,
        width: count * HELP_COLUMN + (count - 1) * HELP_GAP,
        height: all as u16,
        keys: if all > page {
            &scrolls
        } else {
            &[("any key", "closes")]
        },
    };
    let content = super::frame::open(frame, area, pal, &window);
    let top = scroll.min(all.saturating_sub(page));
    let places = Layout::horizontal(columns.iter().map(|_| Constraint::Fill(1)))
        .spacing(HELP_GAP)
        .split(content);
    for (lines, place) in columns.into_iter().zip(places.iter()) {
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(top)
            .take(page)
            .map(|l| help_line(l, pal))
            .collect();
        frame.render_widget(Paragraph::new(shown), *place);
    }
}

/// Draws a message in a bordered box that clears what is under it.
fn render_notice(frame: &mut Frame, area: Rect, n: &Notice, pal: &Palette) {
    let ink = if n.error { pal.error } else { pal.hi };
    let block = super::frame::message(pal, ink, &n.title);
    let lines: Vec<Line> = n.lines.iter().map(|l| Line::raw(l.clone())).collect();
    frame.render_widget(aekit::tui::ratatui::widgets::Clear, area);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(aekit::tui::ratatui::widgets::Wrap { trim: false })
            .block(block),
        area,
    );
}

/// The key hints: each key in the accent color, its meaning beside it, and at
/// the right whether telemetry arrives and when the view was last refreshed.
fn footer(app: &App, pal: &Palette, area_width: u16, hidden: Option<Hidden>) -> Line<'static> {
    let plain = Style::default().fg(pal.color(pal.fg));
    let dim = Style::default().fg(pal.color(pal.inactive));
    let accent = Style::default().fg(pal.color(pal.hi));
    if let Some(note) = &app.note {
        return Line::styled(format!(" {note}"), accent);
    }
    if app.editing {
        return Line::styled(
            format!(" filter: {}_   enter apply   esc cancel", app.draft),
            plain,
        );
    }
    let status = refresh_status(app, pal, area_width);
    // The status keeps its place at the right, so the hints get what is left.
    let room = usize::from(area_width).saturating_sub(status.width() + 1);
    let mut hints = keys::footer_hints();
    let width = |hints: &[Hint], gap: usize| {
        hints
            .iter()
            .map(|h| h.key.chars().count() + 1 + h.verb.chars().count() + gap)
            .sum::<usize>()
    };
    let alert = hidden.map(|h| {
        let noun = if h.count == 1 { "panel" } else { "panels" };
        let long = format!(
            "{} {noun} hidden, {} rows show all  ",
            h.count, h.needs_height
        );
        if width(&hints, HINT_GAP) + long.chars().count() <= room {
            long
        } else {
            format!("{} hidden, {} rows  ", h.count, h.needs_height)
        }
    });
    let room = room.saturating_sub(alert.as_ref().map_or(0, |a| a.chars().count()));
    // Help lists every key, so on a narrow screen the hints that are not about
    // moving around go first.
    for key in OPTIONAL_HINTS {
        if width(&hints, HINT_GAP) > room {
            hints.retain(|h| h.key != key);
        }
    }
    let gap = if width(&hints, WIDE_HINT_GAP) <= room {
        WIDE_HINT_GAP
    } else {
        HINT_GAP
    };
    let mut spans = vec![Span::raw(" ")];
    spans.extend(alert.map(|a| Span::styled(a, accent)));
    for hint in hints {
        spans.push(Span::styled(hint.key, accent.add_modifier(Modifier::BOLD)));
        spans.push(Span::styled(format!(" {}", hint.verb), dim));
        spans.push(Span::raw(" ".repeat(gap)));
    }
    let used: usize = spans.iter().map(Span::width).sum();
    let fill = usize::from(area_width).saturating_sub(used + status.width());
    spans.push(Span::raw(" ".repeat(fill)));
    spans.extend(status.spans);
    Line::from(spans)
}

/// The blank cells between two key hints, and between them on a wide screen.
const HINT_GAP: usize = 1;
const WIDE_HINT_GAP: usize = 4;
/// The hints a narrow screen gives up, first to last.
const OPTIONAL_HINTS: [&str; 3] = ["t", "e", "v"];
/// The width from which the footer names the telemetry state.
const TELEMETRY_WIDTH: u16 = 130;

/// What the right end of the footer says: when the data was last read, or why
/// the last read failed. The time is the snapshot's own clock, so it moves only
/// when a refresh really finished.
fn refresh_status(app: &App, pal: &Palette, area_width: u16) -> Line<'static> {
    let ink = |ink| Style::default().fg(pal.color(ink));
    if let Some(e) = &app.error {
        let room = usize::from(area_width / 2);
        let text = fit(&format!("refresh failed: {e} "), room);
        return Line::from(Span::styled(text, ink(pal.error)));
    }
    if let Some((done, total)) = app.indexing {
        let text = format!("indexing {done}/{total} files ");
        return Line::from(Span::styled(text, ink(pal.inactive)));
    }
    let Some(d) = &app.data else {
        return Line::default();
    };
    let mut spans = Vec::new();
    if let Some(mode) = app.telemetry.filter(|_| area_width >= TELEMETRY_WIDTH) {
        let (cue, color) = match mode {
            Mode::OnReceiving | Mode::OnRunning => (Cue::Fine, pal.live),
            Mode::OnCollectorDown => (Cue::Watch, pal.warn),
            _ => (Cue::Unknown, pal.inactive),
        };
        let text = format!("{}{}   ", app.icon.mark(cue), mode.footer());
        spans.push(Span::styled(text, ink(color)));
    }
    if let Some(run) = d.sync.as_ref().filter(|_| area_width >= TELEMETRY_WIDTH) {
        let (cue, color) = match (&run.problem, run.success) {
            (Some(_), _) => (Cue::Watch, pal.warn),
            (None, Some(_)) => (Cue::Fine, pal.live),
            (None, None) => (Cue::Unknown, pal.inactive),
        };
        let text = format!("{}sync: {}   ", app.icon.mark(cue), sync_word(run, d.now));
        spans.push(Span::styled(text, ink(color)));
    }
    let text = format!("updated {} {} ", clock(d.now), crate::tz::short(d.now));
    spans.push(Span::styled(text, ink(pal.inactive)));
    Line::from(spans)
}

fn sync_word(run: &LastRun, now: i64) -> String {
    match (&run.problem, run.success) {
        (Some(_), _) => "failed".to_string(),
        (None, Some(at)) => format!("{} ago", panels::age(now - at)),
        (None, None) => "not yet".to_string(),
    }
}

/// The sync line of the details: when it last worked, and why it fails now.
fn sync_note(run: &LastRun, now: i64) -> String {
    let worked = run
        .success
        .map(|at| format!("{} ago", panels::age(now - at)));
    match (&run.problem, worked) {
        (None, None) => "Sync is on and has not run yet".to_string(),
        (None, Some(ago)) => format!("Sync worked {ago}"),
        (Some(why), worked) => format!(
            "Sync failed: {} (last worked: {})",
            why.replace(char::is_control, " "),
            worked.as_deref().unwrap_or("never")
        ),
    }
}

/// `Aug 31`, the date of a day number without its year.
fn month_name_day(day: i64) -> String {
    super::fmt::month_day(&date_key(day))
}

fn range_label(data: &Data) -> String {
    match data.range.days(data.now) {
        Some((first, past)) if past - first == 1 => {
            format!(
                "{} {}, {}",
                data.range.label(),
                month_name_day(first),
                &date_key(first)[..4]
            )
        }
        Some((first, past)) => format!(
            "{} {} to {}, {}",
            data.range.label(),
            month_name_day(first),
            month_name_day(past - 1),
            &date_key(past - 1)[..4]
        ),
        None => "all time".to_string(),
    }
}

/// `Aug 31`, the date without its year.
fn month_day(timestamp: i64) -> String {
    month_name_day(day_of(timestamp))
}

/// `Aug 31 to Sep 3`, or just the date when the span is one day.
fn date_span(span: TimeSpan) -> String {
    let (first, last) = (month_day(span.start), month_day(span.end - 1));
    if first == last {
        first
    } else {
        format!("{first} to {last}")
    }
}

/// `12:00`, the time of day the span reaches.
fn reaches(span: TimeSpan) -> String {
    clock(span.end - 1)[..5].to_string()
}

/// The context line: the period so far and the one it is compared with, and
/// the elapsed span they share. Returns the current part and the rest, in the
/// longest form that fits `room`.
fn context(c: &Comparison, room: usize) -> (String, String) {
    let (w, p) = (c.windows, c.period);
    let span = elapsed_text(w.current.seconds());
    let forms = [
        (
            format!(
                "{} {} until {}",
                p.label(),
                date_span(w.current),
                reaches(w.current)
            ),
            format!(
                "  vs  {} {} until {}  (same span {span})",
                p.previous_label(),
                date_span(w.previous),
                reaches(w.previous)
            ),
        ),
        (
            format!("{} {}", p.label(), date_span(w.current)),
            format!(
                "  vs  {} {}  (same span {span})",
                p.previous_label(),
                date_span(w.previous)
            ),
        ),
        (
            p.label().to_string(),
            format!("  vs  {}  (same {span})", p.previous_label()),
        ),
    ];
    let fits = |(a, b): &(String, String)| a.chars().count() + b.chars().count() <= room;
    let last = forms[2].clone();
    forms.into_iter().find(fits).unwrap_or(last)
}

/// The context line of the header: the comparison when the range is a period,
/// else the range and its dates alone.
fn context_line(d: &Data, room: usize) -> (String, String) {
    match &d.comparison {
        Some(c) => context(c, room),
        None => {
            let label = range_label(d);
            let rest = "  (no previous period to compare)";
            if label.chars().count() + rest.chars().count() <= room {
                (label, rest.to_string())
            } else {
                (label, String::new())
            }
        }
    }
}

/// One metric of the header: its name, its value, and when the range is a
/// period the value before and the change.
struct Metric {
    name: &'static str,
    now: String,
    before: Option<String>,
    amount: String,
    percent: String,
    /// The change itself, whose sign picks the color.
    change: f64,
    /// Said after the value when it is partly an estimate.
    note: Option<String>,
}

impl Metric {
    fn alone(name: &'static str, now: String) -> Metric {
        Metric {
            name,
            now,
            before: None,
            amount: String::new(),
            percent: String::new(),
            change: 0.0,
            note: None,
        }
    }
}

/// The cost with a leading `~` and the estimate note when part of it is one.
fn cost_text(d: &Data, usd: f64) -> (String, Option<String>) {
    match d.totals.estimate_label() {
        Some(label) => (format!("~{}", money(usd)), Some(format!(" ({label})"))),
        None => (money(usd), None),
    }
}

fn metrics(d: &Data) -> [Metric; 3] {
    let (now_cost, cost_note) = cost_text(d, d.totals.cost_usd);
    let Some(c) = &d.comparison else {
        let mut cost = Metric::alone("cost", now_cost);
        cost.note = cost_note;
        return [
            cost,
            Metric::alone("tokens", compact(d.totals.tokens())),
            Metric::alone("messages", d.totals.messages.to_string()),
        ];
    };
    let (cost, tokens, messages) = (c.cost(), c.tokens(), c.messages());
    [
        Metric {
            name: "cost",
            now: cost_text(d, c.current.cost_usd).0,
            before: Some(money(c.previous.cost_usd)),
            amount: signed_money(cost.amount),
            percent: signed_percent(cost.percent, c.current.cost_usd > 0.0),
            change: cost.amount,
            note: cost_note,
        },
        Metric {
            name: "tokens",
            now: compact(c.current.tokens()),
            before: Some(compact(c.previous.tokens())),
            amount: signed_compact(tokens.amount),
            percent: signed_percent(tokens.percent, c.current.tokens() > 0),
            change: tokens.amount,
            note: None,
        },
        Metric {
            name: "messages",
            now: c.current.messages.to_string(),
            before: Some(c.previous.messages.to_string()),
            amount: signed_count(messages.amount),
            percent: signed_percent(messages.percent, c.current.messages > 0),
            change: messages.amount,
            note: None,
        },
    ]
}

/// The context line of the header body, in the longest form that fits `room`.
fn context_row(d: &Data, pal: &Palette, room: usize) -> Line<'static> {
    let accent = Style::default()
        .fg(pal.color(pal.hi))
        .add_modifier(Modifier::BOLD);
    let plain = Style::default().fg(pal.color(pal.fg));
    let (now, rest) = context_line(d, room);
    Line::from(vec![Span::styled(now, accent), Span::styled(rest, plain)])
}

/// Cost, tokens and messages, with the previous period's value and the change
/// for a period.
fn metric_lines(d: &Data, pal: &Palette) -> Vec<Line<'static>> {
    let plain = Style::default().fg(pal.color(pal.fg));
    let mut lines = Vec::new();
    for m in metrics(d) {
        let tint = if m.change > 0.0 {
            pal.warn
        } else if m.change < 0.0 {
            pal.live
        } else {
            pal.fg
        };
        let mut spans = vec![
            Span::styled(format!("{:<9}", m.name), plain),
            Span::styled(
                format!("{:>11}", m.now),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ];
        if let Some(before) = &m.before {
            spans.push(Span::styled(format!("   vs{before:>11}   "), plain));
            spans.push(Span::styled(
                format!("{:>9} {:>8}", m.amount, m.percent),
                Style::default().fg(pal.color(tint)),
            ));
        }
        if let Some(note) = &m.note {
            spans.push(Span::styled(note.clone(), plain));
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// Whose usage the figures are and in which time zone. Weeks say which day they
/// start on.
fn zone_note(app: &App) -> String {
    let zone = match app.range {
        Range::ThisWeek(w) | Range::LastWeek(w) => {
            format!("{}, weeks start {}", crate::tz::label(), w.short())
        }
        _ => crate::tz::label().to_string(),
    };
    let Some(data) = app.data.as_ref() else {
        return zone;
    };
    [data.accounts.label(app.mask_account), &data.machines.shown]
        .into_iter()
        .filter(|name| !name.is_empty())
        .fold(zone, |note, name| format!("{note}, {name}"))
}

/// The gap between the two columns of the details, with a rule in the middle.
const COLUMN_GAP: usize = 3;
/// The least width the budget column needs to draw a limit with its bar, the
/// percent and the verdict. Under it the details stack their rows.
const BUDGET_MIN: usize = 44;

/// What the details window shows: a first line across the width, then the
/// comparison with the previous period and the budget.
struct Details {
    top: Line<'static>,
    /// How sync goes, None while it is off.
    sync: Option<Line<'static>>,
    /// Cost, tokens and messages.
    left: Vec<Line<'static>>,
    /// The budget, drawn beside the metrics when `split` is set and under
    /// them otherwise.
    right: Vec<Line<'static>>,
    /// The width of the left column when the two sit side by side.
    split: Option<usize>,
}

impl Details {
    /// The metrics and the budget sit in two columns when the budget column
    /// can have its least width and stack otherwise, so a narrow terminal
    /// loses no figure.
    fn new(app: &App, d: &Data, pal: &Palette, width: usize) -> Details {
        let left = metric_lines(d, pal);
        let side = left.iter().map(Line::width).max().unwrap_or(0);
        let split = (width >= side + COLUMN_GAP + BUDGET_MIN).then_some(side);
        let room = split.map_or(width, |side| width - side - COLUMN_GAP);
        Details {
            top: context_row(d, pal, width),
            sync: d.sync.as_ref().map(|run| {
                let ink = if run.problem.is_some() {
                    pal.warn
                } else {
                    pal.inactive
                };
                let text = fit(&sync_note(run, d.now), width);
                Line::styled(text, Style::default().fg(pal.color(ink)))
            }),
            left,
            right: budget::lines(d, pal, app.icon, room),
            split,
        }
    }

    /// The rows it takes: the first line, whose usage it is, sync and the
    /// columns.
    fn rows(&self) -> usize {
        3 + usize::from(self.sync.is_some())
            + match self.split {
                Some(_) => self.left.len().max(self.right.len()),
                None => self.left.len() + self.right.len(),
            }
    }
}

/// The widest the details window gets.
const DETAILS_WIDTH: u16 = 150;

/// The window with the figures behind the boxes: the range against the period
/// before it, every limit, and where the numbers come from.
fn render_details(frame: &mut Frame, area: Rect, app: &App, pal: &Palette) {
    let Some(d) = &app.data else { return };
    let width = area
        .width
        .saturating_sub(super::frame::WINDOW_COLUMNS + 2)
        .min(DETAILS_WIDTH);
    let details = Details::new(app, d, pal, usize::from(width));
    let window = super::frame::Window {
        title: "Details",
        ink: pal.hi,
        width,
        height: u16::try_from(details.rows()).unwrap_or(u16::MAX),
        keys: &[("any key", "closes")],
    };
    let content = super::frame::open(frame, area, pal, &window);
    let [top, zone, sync, _, rest] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(u16::from(details.sync.is_some())),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(content);
    frame.render_widget(Paragraph::new(details.top), top);
    let whose = Line::from(super::frame::dim(pal, zone_note(app)));
    frame.render_widget(Paragraph::new(whose), zone);
    if let Some(line) = details.sync {
        frame.render_widget(Paragraph::new(line), sync);
    }
    let Some(side) = details.split else {
        let mut lines = details.left;
        lines.extend(details.right);
        frame.render_widget(Paragraph::new(lines), rest);
        return;
    };
    let [left, rule, right] = Layout::horizontal([
        Constraint::Length(side as u16),
        Constraint::Length(COLUMN_GAP as u16),
        Constraint::Min(0),
    ])
    .areas(rest);
    frame.render_widget(Paragraph::new(details.left), left);
    let edge = Style::default().fg(pal.color(pal.border));
    let bar = Line::styled("\u{2502}", edge).centered();
    let bars = vec![bar; usize::from(rule.height)];
    frame.render_widget(Paragraph::new(bars), rule);
    frame.render_widget(Paragraph::new(details.right), right);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{LiveView, Range};
    use crate::UsageEvent;
    use aekit::tui::ratatui::backend::TestBackend;
    use aekit::tui::ratatui::Terminal;

    const NOW: i64 = 1_788_400_000;

    fn screen(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn app_with(events: &[UsageEvent]) -> App {
        let mut app = App::new(Range::All);
        app.data = Some(Data::build(
            events,
            LiveView::default(),
            NOW,
            Range::All,
            "",
        ));
        app
    }

    fn event(model: &str, repo: &str, cost: f64) -> UsageEvent {
        UsageEvent {
            event_id: format!("{model}{repo}"),
            timestamp: NOW - 60,
            session_id: "s".into(),
            model: model.into(),
            repo: repo.into(),
            input_tokens: 1_500,
            cost_usd: cost,
            ..UsageEvent::default()
        }
    }

    fn yesterday(model: &str, repo: &str, cost: f64) -> UsageEvent {
        UsageEvent {
            event_id: format!("y{model}{repo}{cost}"),
            timestamp: NOW - 86_400 - 60,
            ..event(model, repo, cost)
        }
    }

    fn app_for(range: Range, events: &[UsageEvent]) -> App {
        let mut app = App::new(range);
        app.data = Some(Data::build(events, LiveView::default(), NOW, range, ""));
        app
    }

    #[test]
    fn the_header_and_both_tables_show_the_totals_and_rows() {
        let app = app_with(&[event("opus", "alpha", 12.5), event("sonnet", "beta", 1.25)]);
        let text = screen(&app, 100, 30);
        assert!(text.contains("$13.75"), "{text}");
        assert!(text.contains("messages") && text.contains("1.5K"), "{text}");
        assert!(text.contains("opus") && text.contains("alpha"), "{text}");
        assert!(
            text.contains("Models") && text.contains("Projects"),
            "{text}"
        );
    }

    #[test]
    fn a_range_that_is_not_a_period_has_no_comparison() {
        let mut app = app_with(&[event("opus", "a", 1.0)]);
        app.details = true;
        let text = screen(&app, 100, 30);
        assert!(text.contains("(no previous period to compare)"), "{text}");
        assert!(!text.contains(" vs "), "{text}");
    }

    #[test]
    fn the_details_show_both_periods_and_the_change_in_cost_tokens_and_messages() {
        let app = app_for(
            Range::Today,
            &[
                event("opus", "alpha", 12.5),
                event("sonnet", "beta", 1.25),
                yesterday("opus", "alpha", 10.0),
            ],
        );
        let mut app = app;
        app.details = true;
        let text = screen(&app, 130, 30);
        for want in [
            "today",
            "yesterday",
            "same span",
            "$13.75",
            "$10.00",
            "+$3.75",
            "+37.5%",
            "+1",
            "UTC",
        ] {
            assert!(text.contains(want), "missing {want}:\n{text}");
        }
        // Messages: 2 now against 1 before, tokens 3.0K against 1.5K.
        assert!(text.contains("+100%") && text.contains("+1.5K"), "{text}");
    }

    #[test]
    fn a_period_with_no_previous_spend_says_new_not_a_percent() {
        let text = screen(
            &app_for(Range::Today, &[event("opus", "alpha", 2.0)]),
            100,
            30,
        );
        assert!(text.contains("new"), "{text}");
        assert!(!text.contains("inf") && !text.contains("NaN"), "{text}");
    }

    #[test]
    fn a_fall_in_spend_reads_with_a_minus_sign() {
        let app = app_for(
            Range::Today,
            &[event("opus", "a", 1.0), yesterday("opus", "a", 4.0)],
        );
        assert!(screen(&app, 100, 30).contains("-75.0% vs yesterday"));
        let mut app = app;
        app.details = true;
        let text = screen(&app, 100, 30);
        assert!(text.contains("-$3.00") && text.contains("-75.0%"), "{text}");
    }

    #[test]
    fn every_panel_draws_with_live_data() {
        let now_event = UsageEvent {
            timestamp: NOW - 20,
            ..event("claude-opus-5", "alpha", 0.5)
        };
        let live = crate::query::live_view(
            std::slice::from_ref(&now_event),
            std::slice::from_ref(&now_event),
            std::slice::from_ref(&now_event),
            NOW,
        );
        let mut app = App::new(Range::LastDays(30));
        app.data = Some(Data::build(
            std::slice::from_ref(&now_event),
            live,
            NOW,
            Range::LastDays(30),
            "",
        ));
        let text = screen(&app, 100, 30);
        for want in [
            "Spend per day",
            "Tokens per day",
            "Models",
            "Projects",
            "Live sessions",
            "Sessions per day",
            "live",
            "opus-5",
        ] {
            assert!(text.contains(want), "missing {want}:\n{text}");
        }
    }

    #[test]
    fn the_models_table_compares_each_model_with_the_previous_period() {
        let mut app = app_for(
            Range::Today,
            &[
                event("claude-opus-5", "alpha", 12.5),
                yesterday("claude-opus-5", "alpha", 10.0),
                yesterday("claude-haiku-5", "alpha", 0.5),
            ],
        );
        app.spend_view = crate::tui::app::SpendView::Total;
        let text = screen(&app, 190, 40);
        let rows: Vec<&str> = text
            .lines()
            .filter_map(|l| l.split('\u{2502}').nth(1))
            .filter(|r| r.contains("opus-5") || r.contains("haiku-5"))
            .collect();
        assert_eq!(rows.len(), 2, "{text}");
        // Opus: $12.50 now, $10.00 before, +$2.50 and +25.0%.
        let opus = rows.iter().find(|r| r.contains("opus-5")).unwrap();
        for want in ["$12.50", "$10.00", "+$2.50", "+25.0%"] {
            assert!(opus.contains(want), "{want}: {opus}");
        }
        // Haiku was used only yesterday: nothing now, down 100%.
        let haiku = rows.iter().find(|r| r.contains("haiku-5")).unwrap();
        for want in ["$0.00", "$0.50", "-$0.50", "-100%"] {
            assert!(haiku.contains(want), "{want}: {haiku}");
        }
        assert!(text.contains("vs yesterday"), "{text}");
    }

    #[test]
    fn a_narrow_screen_drops_the_share_bar_and_keeps_the_names() {
        let app = app_with(&[event("claude-opus-5", "alpha", 12.5)]);
        let wide = screen(&app, 120, 30);
        let narrow = screen(&app, 80, 24);
        let projects = |text: &str| {
            let head = text.lines().find(|l| l.contains("name  ")).unwrap();
            head[head.find("name  ").unwrap()..].to_string()
        };
        assert!(
            wide.contains("share") && wide.contains(panels::METER),
            "{wide}"
        );
        assert!(!projects(&narrow).contains("share"), "{narrow}");
        assert!(
            narrow.contains("opus-5") && narrow.contains("alpha"),
            "{narrow}"
        );
    }

    #[test]
    fn a_screen_below_the_minimum_says_so_instead_of_drawing() {
        let app = app_with(&[]);
        let text = screen(&app, 40, 8);
        assert!(text.contains("Terminal too small"), "{text}");
    }

    #[test]
    fn before_the_first_read_the_view_says_it_is_reading() {
        let app = App::new(Range::All);
        assert!(screen(&app, 80, 24).contains("Reading usage"));
    }

    #[test]
    fn an_empty_range_fills_the_body_with_the_dates_that_have_data() {
        let mut app = app_with(&[]);
        let d = app.data.as_mut().unwrap();
        d.store = crate::tui::data::StoreSpan {
            events: 3,
            first: Some(NOW - 90_000),
            last: Some(NOW - 80_000),
        };
        for (w, h) in [(80, 24), (100, 30), (160, 50)] {
            let text = screen(&app, w, h);
            assert!(text.contains("The store has 3 messages from"), "{text}");
            assert!(text.contains("Press r to step to a longer range"), "{text}");
            assert!(!text.contains("No usage in this range.\n"), "{text}");
        }
    }

    #[test]
    fn an_empty_store_names_the_transcript_folder() {
        let mut app = app_with(&[]);
        app.sources = "/fake/home/.claude/projects".into();
        let text = screen(&app, 80, 24);
        assert!(text.contains("No usage recorded yet"), "{text}");
        assert!(text.contains("/fake/home/.claude/projects"), "{text}");
    }

    #[test]
    fn a_read_failure_shows_in_the_body_with_and_without_old_data() {
        let mut app = App::new(Range::Today);
        app.error = Some("database is locked".into());
        let text = screen(&app, 80, 24);
        assert!(text.contains("Could not read usage"), "{text}");
        assert!(text.matches("database is locked").count() >= 2, "{text}");
        let mut app = app_with(&[event("claude-opus-5", "alpha", 1.0)]);
        app.error = Some("disk I/O error".into());
        let text = screen(&app, 100, 30);
        assert!(text.contains("Refresh failed"), "{text}");
        assert!(text.contains("alpha"), "{text}");
    }

    #[test]
    fn the_spend_and_projects_titles_name_their_view_and_the_others_do_not() {
        let mut app = app_with(&[event("claude-opus-5", "alpha", 12.5)]);
        let text = screen(&app, 120, 30);
        assert!(text.contains("v by model"), "{text}");
        assert!(text.contains("v projects"), "{text}");
        app.focus = crate::tui::sort::Panel::Projects;
        app.key(aekit::tui::ratatui::crossterm::event::KeyEvent::new(
            aekit::tui::ratatui::crossterm::event::KeyCode::Char('v'),
            aekit::tui::ratatui::crossterm::event::KeyModifiers::NONE,
        ));
        assert!(screen(&app, 120, 30).contains("v agents"));
    }

    #[test]
    fn the_header_shows_the_full_email_until_the_mask_is_on() {
        let mut app = app_with(&[event("claude-opus-5", "alpha", 1.0)]);
        if let Some(d) = app.data.as_mut() {
            d.accounts.shown = "dev@example.com".to_string();
            d.accounts.masked = "example".to_string();
        }

        let open = screen(&app, 120, 30);
        app.mask_account = true;
        let masked = screen(&app, 120, 30);

        assert!(open.contains("dev@example.com"), "{open}");
        assert!(
            masked.contains("example") && !masked.contains("dev@"),
            "{masked}"
        );
    }

    #[test]
    fn the_help_window_fits_every_supported_size_and_names_the_panels() {
        for (w, h) in [(80, 24), (100, 30), (160, 60)] {
            let mut app = app_with(&[event("claude-opus-5", "alpha", 1.0)]);
            app.help = Some(0);
            let text = screen(&app, w, h);
            assert!(text.contains("Navigation"), "{w}x{h}: {text}");
            if h >= 60 {
                // The whole table fits on a tall screen.
                for group in [
                    "Periods",
                    "Views",
                    "Sorting",
                    "Filtering",
                    "Refresh",
                    "Quit",
                ] {
                    assert!(text.contains(group), "{w}x{h}: {text}");
                }
                assert!(text.contains("Spend, Projects"), "{w}x{h}");
            }
            assert!(text.contains("closes"), "{w}x{h}");
            // Every line of the window is inside the screen.
            assert_eq!(text.lines().count(), usize::from(h));
        }
    }

    #[test]
    fn every_help_line_fits_the_narrowest_window() {
        for line in super::keys::help_lines() {
            if let super::keys::HelpLine::Key {
                shown,
                text,
                panels,
            } = line
            {
                let width = 11 + 41 + panels.chars().count();
                assert!(shown.chars().count() <= 10, "{shown}");
                assert!(text.chars().count() <= 40, "{text}");
                assert!(width <= 76, "{shown}: {width}");
            }
        }
    }

    #[test]
    fn the_footer_hints_the_main_keys_and_drops_the_optional_ones_first() {
        let app = App::new(Range::All);
        for width in [80, 100, 140, 160] {
            let text = screen(&app, width, 30);
            for hint in ["Tab panel", "r range", "? help", "q quit"] {
                assert!(text.contains(hint), "{width}: {hint}");
            }
            for gone in ["d day", "w week", "m month", "a all", "/ filter"] {
                assert!(!text.contains(gone), "{width}: {gone}");
            }
        }
    }

    #[test]
    fn the_footer_shows_when_the_data_was_read() {
        let app = app_with(&[]);
        assert!(screen(&app, 160, 30).contains("updated 01:46:40 UTC"));
        let short = screen(&app, 80, 24);
        assert!(short.contains("updated 01:46"), "{short}");
    }

    #[test]
    fn the_footer_names_the_telemetry_state_on_a_wide_screen_only() {
        use crate::telemetry_status::Mode;
        let mut app = app_with(&[]);
        app.telemetry = Some(Mode::OffNotConfigured);
        assert!(screen(&app, 150, 30).contains("telemetry: off (not configured)"));
        assert!(!screen(&app, 80, 24).contains("telemetry:"));
        app.telemetry = Some(Mode::OnRunning);
        assert!(screen(&app, 150, 30).contains("telemetry: on, collector running"));
    }

    fn sync_app(run: Option<LastRun>) -> App {
        let mut app = app_with(&[event("opus", "alpha", 2.0)]);
        app.telemetry = Some(crate::telemetry_status::Mode::OnReceiving);
        app.data.as_mut().unwrap().sync = run;
        app
    }

    #[test]
    fn the_footer_says_how_sync_goes_only_while_it_is_on() {
        let now = sync_app(None).data.unwrap().now;
        let worked = LastRun {
            success: Some(now - 300),
            problem: None,
        };
        let failed = LastRun {
            problem: Some("no token".into()),
            ..worked.clone()
        };
        assert!(!screen(&sync_app(None), 150, 30).contains("sync:"));
        let ran = screen(&sync_app(Some(worked)), TELEMETRY_WIDTH, 30);
        assert!(ran.contains("sync: 5m ago"), "{ran}");
        assert!(ran.contains("updated 01:46:40 UTC"), "{ran}");
        assert!(screen(&sync_app(Some(failed)), 150, 30).contains("sync: failed"));
    }

    #[test]
    fn the_title_keeps_the_name_of_a_machine_that_is_not_this_one() {
        let mut app = app_with(&[event("opus", "alpha", 2.0)]);
        app.filter = "a filter that takes room".into();
        let machines = &mut app.data.as_mut().unwrap().machines;
        machines.local = "me".into();
        machines.choices = vec!["me".into(), "far".into()];
        machines.shown = "studio mac".into();
        machines.key = Some("me".into());
        let here = screen(&app, 80, 30);
        app.data.as_mut().unwrap().machines.key = Some("far".into());
        let far = screen(&app, 80, 30);

        assert!(!here.contains("studio mac"), "{here}");
        assert!(far.contains("studio mac"), "{far}");
    }

    #[test]
    fn the_details_name_the_last_sync_and_its_error() {
        let mut app = sync_app(Some(LastRun {
            success: None,
            problem: Some("no token\u{1b}".into()),
        }));
        app.details = true;
        let text = screen(&app, 150, 40);
        assert!(text.contains("Sync failed: no token"), "{text}");
        assert!(text.contains("last worked: never"), "{text}");
    }

    #[test]
    fn a_failed_refresh_is_named_in_the_footer_and_the_data_stays() {
        let mut app = app_with(&[event("opus", "alpha", 2.0)]);
        app.error = Some("database is busy".into());
        let text = screen(&app, 120, 30);
        assert!(text.contains("refresh failed: database is busy"), "{text}");
        assert!(text.contains("$2.00"), "the last good data stays:\n{text}");
        assert!(!text.contains("updated"), "{text}");
    }

    #[test]
    fn the_sessions_table_names_each_day_once_and_lists_its_sessions() {
        let session = |id: &str, ts: i64, cost: f64| UsageEvent {
            event_id: format!("{id}{ts}"),
            timestamp: ts,
            session_id: id.into(),
            model: "claude-opus-5".into(),
            repo: "alpha".into(),
            cost_usd: cost,
            ..UsageEvent::default()
        };
        // Today is Thursday 09-03, one day back is Wednesday 09-02.
        let events = [
            session("aaaaaaaa-1", NOW - 60, 1.0),
            session("bbbbbbbb-2", NOW - 50, 2.0),
            session("cccccccc-3", NOW - 86_400, 3.0),
        ];
        let live = LiveView::default();
        let mut app = App::new(Range::All);
        app.data = Some(Data::build(&events, live, NOW, Range::All, ""));
        let text = screen(&app, 160, 50);
        let ids = ["aaaaaaaa", "bbbbbbbb", "cccccccc"];
        let rows: Vec<&str> = text
            .lines()
            .filter_map(|l| l.split('\u{2502}').nth(3))
            .filter(|r| ids.iter().any(|id| r.contains(id)))
            .collect();
        assert_eq!(rows.len(), 3, "{text}");
        assert!(
            rows[0].contains("Thu 09-03") && rows[0].contains("bbbbbbbb"),
            "{rows:?}"
        );
        assert!(
            !rows[1].contains("09-03") && rows[1].contains("aaaaaaaa"),
            "{rows:?}"
        );
        assert!(
            rows[2].contains("Wed 09-02") && rows[2].contains("cccccccc"),
            "{rows:?}"
        );
    }

    #[test]
    fn the_session_list_shows_each_session_once_with_only_its_totals() {
        let session = |id: &str, ts: i64, repo: &str| UsageEvent {
            event_id: format!("{id}{ts}"),
            session_id: id.into(),
            timestamp: ts,
            ..event("claude-opus-5", repo, 1.0)
        };
        let events = [
            session("a", NOW - 20, "alpha"),
            session("b", NOW - 600, "beta"),
            session("c", NOW - 86_400, "gamma"),
            session("c", NOW - 2 * 86_400, "gamma"),
        ];
        let live = crate::query::live_view(&events, &events, &[], NOW);
        let mut app = App::new(Range::All);
        app.layout = crate::tui::layout::Layout::parse("A=session.list").unwrap();
        app.data = Some(Data::build(&events, live, NOW, Range::All, ""));

        let text = screen(&app, 100, 30);

        for (word, repo) in [("live", "alpha"), ("idle", "beta"), ("Wed 09-02", "gamma")] {
            let rows: Vec<&str> = text.lines().filter(|l| l.contains(repo)).collect();
            assert!(rows.len() == 1 && rows[0].contains(word), "{repo}: {text}");
        }
        assert!(text.contains("$2.00"), "{text}");
        assert!(!text.contains("msgs"), "{text}");
    }

    #[test]
    fn the_footer_shows_the_draft_while_editing_and_the_filter_once_set() {
        let mut app = App::new(Range::All);
        app.editing = true;
        app.draft = "opus".into();
        assert!(screen(&app, 100, 30).contains("filter: opus_"));
        app.editing = false;
        app.filter = "opus".into();
        assert!(screen(&app, 100, 30).contains("filter opus"));
    }

    #[test]
    fn the_mono_theme_draws_no_foreground_color() {
        let mut app = app_with(&[event("claude-opus-4-1", "a/b", 1.0)]);
        app.theme = super::super::theme::Theme::Mono;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| render(f, &app)).unwrap();
        let colored = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .filter(|c| c.fg != aekit::tui::ratatui::style::Color::Reset)
            .count();
        assert_eq!(colored, 0);
    }

    #[test]
    fn the_details_name_each_period_its_previous_one_and_their_exact_utc_dates() {
        use crate::query::WeekStart;
        // Thursday 2026-09-03 01:46:40 UTC, so 1h 46m into the day.
        for (range, want) in [
            (
                Range::Today,
                "today Sep 3 until 01:46  vs  yesterday Sep 2 until 01:46  (same span 1h 46m)",
            ),
            (
                Range::ThisWeek(WeekStart::Monday),
                "this week Aug 31 to Sep 3 until 01:46  vs  last week Aug 24 to Aug 27 until 01:46  (same span 3d 1h)",
            ),
            (
                Range::CurrentMonth,
                "this month Sep 1 to Sep 3 until 01:46  vs  last month Aug 1 to Aug 3 until 01:46  (same span 2d 1h)",
            ),
            // The other ranges have no previous period.
            (Range::LastWeek(WeekStart::Monday), "last week Aug 24 to Aug 30, 2026"),
            (Range::LastMonth, "last month Aug 1 to Aug 31, 2026"),
            (Range::LastDays(30), "last 30 days Aug 5 to Sep 3, 2026"),
            (Range::All, "all time"),
        ] {
            let mut app = app_for(range, &[]);
            app.details = true;
            let text = screen(&app, 140, 30);
            assert!(text.contains(want), "{want}:\n{text}");
            assert!(text.contains("UTC"), "{text}");
        }
        // A week says which day the weeks start on, and moves with it.
        let sunday = Range::ThisWeek(WeekStart::Sunday);
        let mut app = app_for(sunday, &[]);
        app.details = true;
        let text = screen(&app, 140, 30);
        assert!(text.contains("UTC, weeks start Sun"), "{text}");
        assert!(
            text.contains("this week Aug 30 to Sep 3")
                && text.contains("last week Aug 23 to Aug 27"),
            "{text}"
        );
    }

    #[test]
    fn the_context_line_gives_up_detail_before_the_same_span_note() {
        let c = Data::build(&[], LiveView::default(), NOW, Range::Today, "")
            .comparison
            .expect("today compares");
        let mut lengths = Vec::new();
        for room in [110, 80, 50, 40] {
            let (a, b) = context(&c, room);
            let len = a.chars().count() + b.chars().count();
            assert!(len <= room || room < 45, "{room}: {a}{b}");
            assert!(b.contains("same"), "{room}: {b}");
            lengths.push(len);
        }
        assert!(lengths.windows(2).all(|w| w[0] >= w[1]), "{lengths:?}");
    }

    #[test]
    fn the_unpriced_models_show_in_the_header_border() {
        let mut e = event("mystery", "alpha", 0.0);
        e.unpriced = true;
        let app = app_with(&[e]);
        assert!(screen(&app, 80, 24).contains("unpriced: mystery"));
        assert!(screen(&app, 120, 30).contains("unpriced: mystery"));
    }

    #[test]
    fn the_cost_is_marked_unless_it_is_all_from_telemetry() {
        use crate::CostSource;
        let mut exact = event("m", "alpha", 3.0);
        exact.cost_source = CostSource::Telemetry;
        let guess = event("m", "alpha", 1.0);

        let mixed = screen(&app_with(&[exact.clone(), guess.clone()]), 120, 30);
        let all_guess = screen(&app_with(&[guess]), 120, 30);
        let all_exact = screen(&app_with(&[exact]), 120, 30);

        assert!(mixed.contains("~$4.00"), "{mixed}");
        assert!(all_guess.contains("~$1.00"), "{all_guess}");
        assert!(all_exact.contains("$3.00") && !all_exact.contains("~$3.00"));
    }

    #[test]
    fn a_resize_redraws_to_the_new_size() {
        let app = App::new(Range::All);
        assert!(screen(&app, 60, 20).contains("Terminal too small"));
        assert!(!screen(&app, 100, 30).contains("Terminal too small"));
    }

    use super::super::layout::{Layout, ALL};
    use aekit::tui::ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn tabbed_app() -> App {
        let mut app = app_with(&[event("opus", "alpha", 1.0)]);
        app.layout = Layout::default();
        app
    }

    #[test]
    fn a_tab_with_two_panels_stacks_them_and_fills_the_body() {
        let area = Rect::new(0, 0, 100, 30);

        let placed = place(area, &[PanelId::Spend, PanelId::Tokens], None, &[]);

        let (_, top) = placed.panels[0];
        let (_, bottom) = placed.panels[1];
        assert_eq!(top.width, 100);
        assert_eq!(top.y, placed.body.y);
        assert_eq!(top.bottom(), bottom.y);
        assert_eq!(bottom.bottom(), placed.body.bottom());
    }

    #[test]
    fn the_editor_knows_the_rows_of_the_automatic_grid() {
        for n in 1..=9 {
            // Act
            let by_row: Vec<u8> = grid(Rect::new(0, 0, 100, 60), n, 1)
                .iter()
                .map(|(columns, _)| *columns as u8)
                .collect();

            // Assert
            assert_eq!(by_row, auto_rows(n), "{n} panels");
        }
    }

    /// Places the panels and checks that they reach every edge of the body and
    /// that none covers another.
    fn assert_tiles_body(area: Rect, ids: &[PanelId], rows: Option<&[u8]>) -> Placed {
        let placed = place(area, ids, rows, &[]);
        let rects: Vec<Rect> = placed.panels.iter().map(|(_, r)| *r).collect();
        let whole = rects.iter().copied().reduce(|a, b| a.union(b));
        assert_eq!(whole, Some(placed.body));
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.intersects(*b), "{a:?} overlaps {b:?}");
            }
        }
        placed
    }

    #[test]
    fn explicit_rows_tile_the_body_with_a_wide_panel_over_a_pair() {
        // Arrange: the auto grid for 3 panels puts the pair on top instead.
        let area = Rect::new(0, 0, 90, 30);
        let ids = [PanelId::Spend, PanelId::Models, PanelId::Live];

        // Act
        let placed = assert_tiles_body(area, &ids, Some(&[1, 2]));

        // Assert
        let rect = |i: usize| placed.panels[i].1;
        assert_eq!(rect(0).width, 90);
        assert_eq!(rect(1).y, rect(0).bottom());
        assert_eq!(rect(1).y, rect(2).y);
        assert_eq!(rect(1).width, rect(2).width);
        assert_ne!(placed.panels, place(area, &ids, None, &[]).panels);
    }

    #[test]
    fn explicit_rows_that_do_not_add_up_to_the_panels_use_the_auto_grid() {
        let area = Rect::new(0, 0, 100, 30);
        let ids = [PanelId::Spend, PanelId::Tokens, PanelId::Models];

        let short = place(area, &ids, Some(&[1, 1]), &[]);
        let auto = place(area, &ids, None, &[]);

        assert_eq!(short.panels, auto.panels);
    }

    #[test]
    fn explicit_rows_give_way_to_the_auto_grid_on_a_short_body() {
        // Arrange
        let area = Rect::new(0, 0, 100, 14);
        let ids = [PanelId::Spend, PanelId::Tokens, PanelId::Models];

        // Act
        let rows = place(area, &ids, Some(&[1, 1, 1]), &[]);
        let auto = place(area, &ids, None, &[]);
        let tall = place(Rect::new(0, 0, 100, 40), &ids, Some(&[1, 1, 1]), &[]);

        // Assert
        assert_eq!(rows.panels, auto.panels);
        assert!(tall.panels.iter().all(|(_, r)| r.width == 100));
    }

    #[test]
    fn seven_and_eight_panels_all_get_a_place() {
        // Arrange
        let area = Rect::new(0, 0, 120, 40);
        let panels = eight_panels();

        for n in 7..=8 {
            // Act
            let ids = &panels[..n];
            let placed = assert_tiles_body(area, ids, None);

            // Assert
            assert_eq!(placed.panels.len(), n, "{n} panels");
        }
    }

    #[test]
    fn an_editor_refusal_starts_with_an_alert_mark() {
        // Arrange
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        for _ in 0..13 {
            app.key(press(KeyCode::Char('n')));
        }
        let text = screen(&app, 100, 30);

        // Assert
        assert!(text.contains("! At most 12 tabs"), "{text}");
    }

    #[test]
    fn the_title_names_every_tab_and_the_footer_hints_the_tab_key() {
        let app = tabbed_app();

        let text = screen(&app, 140, 30);

        assert!(text.contains("1 Charts"), "{text}");
        assert!(text.contains("2 Breakdown"), "{text}");
        assert!(text.contains("Tab panel"), "{text}");
    }

    #[test]
    fn a_single_tab_layout_shows_no_tabs() {
        let app = app_with(&[event("opus", "alpha", 1.0)]);

        let text = screen(&app, 140, 30);

        assert!(!text.contains("1 All"), "{text}");
    }

    #[test]
    fn brackets_step_through_the_tabs_and_wrap_and_the_numbers_jump() {
        let mut app = tabbed_app();

        app.key(press(KeyCode::Char(']')));
        let second = app.tab;
        app.key(press(KeyCode::Char('[')));
        app.key(press(KeyCode::Char('[')));
        let wrapped = app.tab;
        app.key(press(KeyCode::Char('2')));
        let number = app.tab;
        app.key(press(KeyCode::F(3)));

        assert_eq!((second, wrapped, number, app.tab), (1, 2, 1, 2));
    }

    #[test]
    fn f10_to_f12_select_the_last_tabs_and_a_missing_tab_changes_nothing() {
        let mut app = tabbed_app();
        app.layout = Layout::parse(&twelve_tabs()).unwrap();

        app.key(KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE));
        let twelfth = app.tab;
        app.key(KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE));
        let tenth = app.tab;
        app.layout = Layout::parse("A=spend;B=tokens;C=live;D=models;E=sessions").unwrap();
        app.key(KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE));

        assert_eq!((twelfth, tenth, app.tab), (11, 9, 9));
    }

    #[test]
    fn on_a_narrow_screen_the_tabs_shrink_to_numbers_beside_the_selected_name() {
        let mut app = tabbed_app();
        app.layout = Layout::parse(&twelve_tabs()).unwrap();
        app.go_tab(5);

        let text = screen(&app, MIN_WIDTH, MIN_HEIGHT);
        let title = text.lines().next().unwrap();

        assert!(title.contains(" 6 T6 "), "{title}");
        assert!(title.contains(" 5 ") && title.contains(" 12 "), "{title}");
        assert!(!title.contains("T5"), "{title}");
        assert!(title.contains("all time"), "the range stays: {title}");
    }

    #[test]
    fn a_press_on_a_tab_name_finds_that_tab() {
        let app = tabbed_app();
        for width in [100, 140] {
            let text = screen(&app, width, 30);
            let title = text.lines().next().unwrap();
            for (i, name) in ["Charts", "Breakdown", "Sessions"].iter().enumerate() {
                let x = title.find(name).unwrap() as u16;
                let area = Rect::new(0, 0, width, 1);
                assert_eq!(summary::tab_at(&app, area, x), Some(i), "{title}");
            }
            assert_eq!(summary::tab_at(&app, Rect::new(0, 0, width, 1), 0), None);
        }
    }

    #[test]
    fn the_title_always_names_the_time_zone() {
        use crate::tz::{set, Zone};
        // Arrange
        let mut busy = tabbed_app();
        busy.layout = Layout::parse(&twelve_tabs()).unwrap();
        busy.filter = "a filter that is much longer than the title row has room for".into();
        if let Some(d) = busy.data.as_mut() {
            d.unpriced = 3;
            d.unpriced_models = vec!["a-model-with-a-long-name".into(), "another-one".into()];
        }
        let mut loading = tabbed_app();
        loading.data = None;

        for app in [&tabbed_app(), &busy, &loading] {
            for width in [MIN_WIDTH, 100, 140, 200] {
                for (zone, name) in [(Zone::Utc, "UTC"), (Zone::Fixed(36_000), "Local")] {
                    // Act
                    set(zone);
                    let text = screen(app, width, MIN_HEIGHT);
                    set(Zone::Utc);

                    // Assert
                    let title = text.lines().next().unwrap();
                    assert!(title.trim_end().ends_with(name), "{width}: {title}");
                }
            }
        }
    }

    fn twelve_tabs() -> String {
        (1..=12)
            .map(|i| format!("T{i}=spend"))
            .collect::<Vec<_>>()
            .join(";")
    }

    #[test]
    fn the_focus_moves_to_a_panel_the_new_tab_shows() {
        let mut app = tabbed_app();
        app.focus = crate::tui::sort::Panel::Spend;

        app.key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));

        assert_eq!(app.focus, crate::tui::sort::Panel::Projects);
    }

    #[test]
    fn every_tab_draws_the_same_boxes() {
        for (w, h) in [(MIN_WIDTH, MIN_HEIGHT), (100, 30), (150, 44)] {
            let mut app = tabbed_app();
            let boxes = place(Rect::new(0, 0, w, h), &[], None, &[]).boxes;
            let mut seen: Vec<Vec<String>> = Vec::new();

            for tab in 0..app.layout.tabs.len() {
                app.go_tab(tab as isize);
                let rows: Vec<String> = screen(&app, w, h)
                    .lines()
                    .skip(usize::from(boxes.y))
                    .take(usize::from(boxes.height))
                    .map(str::to_string)
                    .collect();
                assert!(rows[0].contains("Spend"), "{w}x{h}: {rows:?}");
                assert!(rows[0].contains("Limits"), "{w}x{h}: {rows:?}");
                seen.push(rows);
            }
            assert!(seen.iter().all(|s| *s == seen[0]), "{w}x{h}");
        }
    }

    #[test]
    fn no_tab_body_holds_a_budget_panel() {
        // Arrange
        let mut app = tabbed_app();
        let body = usize::from(place(Rect::new(0, 0, 150, 44), &[], None, &[]).body.y);

        for tab in 0..app.layout.tabs.len() {
            // Act
            app.go_tab(tab as isize);
            let text = screen(&app, 150, 44);
            let below: String = text.lines().skip(body).collect::<Vec<_>>().join("\n");

            // Assert
            assert!(!below.contains("No limit"), "tab {tab}:\n{text}");
            assert!(!below.contains("press b"), "tab {tab}:\n{text}");
            assert!(app.tab_ids().iter().all(|id| id.word() != "budget"));
        }
    }

    #[test]
    fn a_saved_layout_with_the_budget_word_draws_like_one_without_it() {
        // Arrange
        let mut old = tabbed_app();
        old.layout = Layout::from_stored(Some(
            "Numbers=models,live,budget;Breakdown=breakdown.skills",
        ))
        .0;
        let mut new = tabbed_app();
        new.layout = Layout::parse("Numbers=models,live;Breakdown=breakdown.skills").unwrap();

        // Act
        let (a, b) = (screen(&old, 100, 30), screen(&new, 100, 30));

        // Assert
        assert_eq!(a, b);
        assert!(a.contains("press b to set a monthly budget"), "{a}");
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn after_a_layout_is_loaded_the_focus_sits_on_a_panel_of_the_shown_tab() {
        let mut app = App::new(Range::All);
        app.layout = Layout::default();

        app.apply_ui_state(&crate::tui::ui_state::UiState::default());

        assert_eq!(app.focus_slot(), Some(PanelId::Models));
    }

    #[test]
    fn a_function_key_past_the_last_tab_does_nothing() {
        let mut app = tabbed_app();
        app.go_tab(1);

        app.key(press(KeyCode::F(6)));

        assert_eq!(app.tab, 1);
    }

    #[test]
    fn the_tab_key_moves_the_panel_focus_and_leaves_the_tab() {
        for mut app in [App::new(Range::All), tabbed_app()] {
            let before = app.focus_slot();

            app.key(press(KeyCode::Tab));

            assert_ne!(app.focus_slot(), before);
            assert_eq!(app.tab, 0);
        }
    }

    #[test]
    fn the_tab_key_wraps_inside_the_panels_of_a_tab() {
        let mut app = tabbed_app();
        app.layout = Layout::parse("History=sessions,spend.daily|").unwrap();
        app.focus = crate::tui::sort::Panel::Spend;

        app.key(press(KeyCode::Tab));

        assert_eq!(app.focus, crate::tui::sort::Panel::Sessions);
    }

    #[test]
    fn from_a_hidden_focus_the_tab_key_lands_on_a_panel_of_the_tab() {
        let mut app = tabbed_app();
        app.focus = crate::tui::sort::Panel::Sessions;

        app.key(press(KeyCode::Tab));

        let slot = app.focus_slot().unwrap();
        assert!(app.tab_ids().contains(&slot), "{slot:?}");
    }

    #[test]
    fn a_tab_with_only_a_retired_word_leaves_the_row_keys_inert() {
        let mut app = app_with(&[event("opus", "alpha", 1.0)]);
        app.layout = Layout::parse("Money=projection;Other=models").unwrap();
        let before = app.sorts;

        let effect = app.key(press(KeyCode::Char('s')));

        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.sorts, before);
    }

    #[test]
    fn every_panel_count_fills_the_tab_body_without_overlap() {
        let area = Rect::new(0, 0, 100, 30);
        for n in 1..=6 {
            let ids: Vec<PanelId> = ALL.iter().copied().take(n).collect();

            let placed = place(area, &ids, None, &[]);

            assert_eq!(placed.panels.len(), n, "{n} panels");
            for (i, (_, a)) in placed.panels.iter().enumerate() {
                assert!(a.y >= placed.body.y && a.bottom() <= placed.footer.y, "{n}");
                for (_, b) in placed.panels.iter().skip(i + 1) {
                    assert!(!a.intersects(*b), "{n} panels overlap");
                }
            }
        }
    }

    #[test]
    fn a_wide_tab_bar_on_a_narrow_screen_keeps_the_selected_name() {
        let names: Vec<String> = (0..9).map(|i| format!("Tab-number-{i:04}")).collect();
        let text = names
            .iter()
            .map(|n| format!("{n}=spend"))
            .collect::<Vec<_>>()
            .join(";");
        let mut app = app_with(&[event("opus", "alpha", 1.0)]);
        app.layout = Layout::parse(&text).unwrap();
        app.go_tab(8);

        let shown = screen(&app, 80, 24);

        assert!(shown.contains("Tab-number-0008"), "{shown}");
    }

    #[test]
    fn the_cursor_keys_do_nothing_on_a_tab_without_charts() {
        let mut app = tabbed_app();
        app.go_tab(2);

        app.key(press(KeyCode::Left));
        app.key(press(KeyCode::Right));

        assert_eq!(app.cursor, None);
    }

    #[test]
    fn e_opens_the_layout_editor_and_escape_closes_it_with_the_layout_as_it_was() {
        // Arrange
        let mut app = tabbed_app();

        // Act
        app.key(press(KeyCode::Char('e')));
        let open = app.editor.is_some();
        let effect = app.key(press(KeyCode::Esc));

        // Assert
        assert!(open);
        assert!(app.editor.is_none());
        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.layout, Layout::default());
    }

    #[test]
    fn a_change_in_the_editor_shows_behind_it_at_once_and_asks_to_store_it() {
        // Arrange
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        let effect = app.key(press(KeyCode::Char('x')));

        // Assert
        assert_eq!(
            effect,
            crate::tui::app::Effect::SaveLayout(
                "Breakdown=breakdown.health,models:2|live,breakdown.tools:2|breakdown.skills,breakdown.agents,breakdown.projects;Sessions=session.list,session.details:2|"
                    .into()
            )
        );
        assert_eq!(app.layout.tabs.len(), 2);
        assert_eq!(app.tab, 0);
        assert!(app.editor.is_some());
    }

    #[test]
    fn escape_after_a_change_keeps_it_and_stores_nothing_more() {
        // Arrange
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));
        app.key(press(KeyCode::Char('x')));

        // Act
        let effect = app.key(press(KeyCode::Esc));

        // Assert
        assert!(app.editor.is_none());
        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.layout.tabs.len(), 2);
    }

    #[test]
    fn a_layout_the_text_form_cannot_hold_is_refused_with_a_message() {
        // Arrange
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));
        if let Some(editor) = app.editor.as_mut() {
            let copy = editor.layout.tabs[0].clone();
            editor.layout.tabs.push(copy);
        }

        // Act
        let effect = app.key(press(KeyCode::Char('l')));

        // Assert
        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.layout, Layout::default());
        assert!(app.editor.is_some_and(|e| e.message.is_some()));
    }

    #[test]
    fn deleting_every_tab_stores_it_and_shows_how_to_add_one() {
        // Arrange
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        for _ in 0..app.layout.tabs.len() {
            app.key(press(KeyCode::Char('x')));
        }
        let editing = screen(&app, 100, 30);
        app.key(press(KeyCode::Esc));
        let closed = screen(&app, 100, 30);

        // Assert
        assert!(app.layout.tabs.is_empty());
        assert!(editing.contains("Press n to add a tab."), "{editing}");
        assert!(closed.contains("Press e, then n to add a tab."), "{closed}");
    }

    #[test]
    fn a_key_that_changes_nothing_in_the_editor_stores_nothing() {
        // Arrange
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        let moved = app.key(press(KeyCode::Char('k')));
        let refused = app.key(press(KeyCode::Char('K')));

        // Assert
        assert_eq!(moved, crate::tui::app::Effect::None);
        assert_eq!(refused, crate::tui::app::Effect::None);
    }

    #[test]
    fn the_old_save_keys_do_nothing_in_the_editor() {
        for key in ['w', 's'] {
            // Arrange
            let mut app = tabbed_app();
            app.key(press(KeyCode::Char('e')));

            // Act
            let effect = app.key(press(KeyCode::Char(key)));

            // Assert
            assert_eq!(effect, crate::tui::app::Effect::None, "{key}");
            assert!(app.editor.is_some(), "{key}");
        }
    }

    fn customised_app() -> App {
        let mut app = app_with(&[event("opus", "alpha", 1.0)]);
        app.layout = Layout::parse("One=spend;Two=tokens").unwrap();
        app.go_tab(1);
        app.range = Range::All;
        app.filter = "alpha".into();
        app.spend_view = crate::tui::app::SpendView::Daily;
        app.projects_view = crate::tui::app::ProjectsView::Agents;
        app.sorts[0] = crate::tui::sort::Sort {
            col: 2,
            desc: false,
        };
        app.selected[2] = 3;
        app
    }

    #[test]
    fn r_asks_before_resetting_and_n_changes_nothing() {
        // Arrange
        let mut app = customised_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        let asked = app.key(press(KeyCode::Char('R')));
        let prompt = screen(&app, 100, 30);
        let answer = app.key(press(KeyCode::Char('n')));

        // Assert
        assert_eq!(asked, crate::tui::app::Effect::None);
        assert!(prompt.contains("Reset layout and view settings to the defaults? [y/N]"));
        assert_eq!(answer, crate::tui::app::Effect::None);
        assert!(app.editor.is_some());
        assert_eq!(app.filter, "alpha");
    }

    #[test]
    fn y_asks_the_loop_to_clear_the_store_and_changes_nothing_in_memory_yet() {
        // Arrange
        let mut app = customised_app();
        app.key(press(KeyCode::Char('e')));
        app.key(press(KeyCode::Char('R')));

        // Act
        let effect = app.key(press(KeyCode::Char('y')));

        // Assert
        assert_eq!(effect, crate::tui::app::Effect::ResetPrefs);
        assert_eq!(app.filter, "alpha");
        assert_eq!(app.layout.tabs.len(), 2);
    }

    #[test]
    fn a_cleared_store_puts_layout_tab_range_views_sorts_and_filter_back() {
        // Arrange
        let mut app = customised_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        let effect = app.reset_done(Ok(()));

        // Assert
        assert_eq!(effect, crate::tui::app::Effect::Requery);
        assert_eq!(app.layout, Layout::default());
        assert_eq!(app.tab, 0);
        assert_eq!(app.range, Range::CurrentMonth);
        assert!(app.filter.is_empty());
        assert_eq!(app.spend_view, crate::tui::app::SpendView::default());
        assert_eq!(app.projects_view, crate::tui::app::ProjectsView::default());
        assert_eq!(
            app.sorts,
            crate::tui::sort::PANELS.map(crate::tui::sort::Panel::default_sort)
        );
        assert!(app.selected.iter().all(|at| *at == 0));
        assert!(app.editor.is_none());
    }

    #[test]
    fn a_failed_clear_changes_nothing_and_says_so_in_the_footer() {
        // Arrange
        let mut app = customised_app();
        app.key(press(KeyCode::Char('e')));

        // Act
        let effect = app.reset_done(Err("database is locked, nothing changed".into()));

        // Assert
        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.layout.tabs.len(), 2);
        assert_eq!(app.tab, 1);
        assert_eq!(app.filter, "alpha");
        assert!(app.editor.is_some());
        let footer = screen(&app, 140, 30);
        assert!(
            footer.contains("Reset failed: database is locked, nothing changed"),
            "{footer}"
        );
    }

    #[test]
    fn a_reset_asks_for_a_requery_when_only_the_filter_or_only_the_range_changed() {
        for (range, filter) in [(Range::CurrentMonth, "alpha"), (Range::All, "")] {
            // Arrange
            let mut app = tabbed_app();
            app.range = range;
            app.filter = filter.into();

            // Act
            let effect = app.reset_done(Ok(()));

            // Assert
            assert_eq!(
                effect,
                crate::tui::app::Effect::Requery,
                "{range:?} {filter}"
            );
        }
    }

    #[test]
    fn a_reset_needs_no_requery_when_the_query_is_already_the_default() {
        // Arrange
        let mut app = tabbed_app();
        app.range = Range::CurrentMonth;
        app.go_tab(2);
        app.key(press(KeyCode::Char('e')));

        // Act
        let effect = app.reset_done(Ok(()));

        // Assert
        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.tab, 0);
        assert!(app.editor.is_none());
    }

    #[test]
    fn the_editor_keeps_every_panel_where_it_is_and_outlines_the_selected_one() {
        // Arrange
        let mut app = tabbed_app();
        let pal = app.theme.palette(app.depth);
        let area = Rect::new(0, 0, 140, 40);
        let places = place(area, app.tab_ids(), app.tab_rows(), app.tab_wide());
        app.key(press(KeyCode::Char('e')));
        app.key(press(KeyCode::Right));

        // Act
        let mut terminal = Terminal::new(TestBackend::new(140, 40)).unwrap();
        terminal.draw(|f| render(f, &app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text = screen(&app, 140, 40);

        // Assert
        for (i, (id, rect)) in places.panels.iter().enumerate() {
            let want = if i == 1 { pal.hi } else { pal.border };
            assert_eq!(buffer[(rect.x, rect.y)].fg, pal.color(want), "{id:?}");
        }
        assert!(text.contains("Models  cost and tokens per model"), "{text}");
        assert!(text.contains("Spend per day"), "{text}");
        assert!(
            text.contains("changes are saved as you make them"),
            "{text}"
        );
    }

    #[test]
    fn the_picker_draws_the_panel_before_it_is_kept_and_stores_it_after() {
        use crate::tui::app::Effect;
        // Arrange
        let mut app = tabbed_app();
        app.layout = Layout::parse("Charts=spend,tokens").unwrap();
        app.go_tab(0);
        app.key(press(KeyCode::Char('e')));

        // Act
        let opened = app.key(press(KeyCode::Char('a')));
        let preview = screen(&app, 100, 30);
        let kept = app.key(press(KeyCode::Enter));

        // Assert
        assert_eq!(opened, Effect::None);
        assert!(preview.contains("Add a panel"), "{preview}");
        assert!(preview.contains("Models  cost and tokens"), "{preview}");
        assert!(preview.contains("opus"), "{preview}");
        assert_eq!(
            kept,
            Effect::SaveLayout("Charts=spend,tokens,models".into())
        );
    }

    #[test]
    fn escape_in_the_picker_takes_the_shown_panel_off_again() {
        let mut app = tabbed_app();
        let before = app.layout.clone();
        app.key(press(KeyCode::Char('e')));
        app.key(press(KeyCode::Char('a')));
        assert_ne!(app.layout, before);

        let effect = app.key(press(KeyCode::Esc));

        assert_eq!(effect, crate::tui::app::Effect::None);
        assert_eq!(app.layout, before);
        assert!(app.editor.is_some());
    }

    #[test]
    fn the_picker_line_scrolls_to_keep_the_chosen_panel_in_view() {
        let mut app = tabbed_app();
        app.layout = Layout::parse("Charts=spend").unwrap();
        app.go_tab(0);
        app.key(press(KeyCode::Char('e')));
        app.key(press(KeyCode::Char('a')));

        for _ in 0..ALL.len() {
            app.key(press(KeyCode::Down));
        }
        let text = screen(&app, 80, 24);

        let line = text.lines().find(|l| l.contains(" Skills ")).unwrap();
        assert!(line.contains(" Health "), "{text}");
    }

    #[test]
    fn a_drag_on_the_dashboard_moves_the_panel_and_stores_the_layout() {
        use crate::tui::app::Effect;
        use aekit::tui::ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        // Arrange
        let mut app = tabbed_app();
        app.area = Rect::new(0, 0, 100, 30);
        app.layout = Layout::parse("Charts=spend|tokens").unwrap();
        app.go_tab(0);
        let places = place(app.area, app.tab_ids(), app.tab_rows(), app.tab_wide());
        let middle = |i: usize| {
            let r: Rect = places.panels[i].1;
            (r.x + r.width / 2, r.y + r.height / 2)
        };
        let event = |kind, (column, row): (u16, u16)| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let left = MouseButton::Left;
        app.mouse(event(MouseEventKind::Down(left), middle(0)));
        let unopened = app.layout.to_text();
        app.key(press(KeyCode::Char('e')));

        // Act
        app.mouse(event(MouseEventKind::Down(left), middle(0)));
        app.mouse(event(MouseEventKind::Drag(left), middle(1)));
        let during = screen(&app, 100, 30);
        let effect = app.mouse(event(MouseEventKind::Up(left), middle(1)));

        // Assert
        assert_eq!(unopened, "Charts=spend|tokens");
        assert!(during.contains("Spend swaps with Tokens"), "{during}");
        assert_eq!(effect, Effect::SaveLayout("Charts=tokens|spend".into()));
    }

    #[test]
    fn shift_with_an_arrow_moves_the_panel_and_types_nothing_in_a_name() {
        let mut app = tabbed_app();
        app.layout = Layout::parse("Charts=spend|tokens").unwrap();
        app.go_tab(0);
        app.key(press(KeyCode::Char('e')));

        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(app.layout.to_text(), "Charts=tokens|spend");

        app.key(press(KeyCode::Char('r')));
        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        app.key(press(KeyCode::Enter));
        assert_eq!(app.layout.tabs[0].name, "Charts");
    }

    #[test]
    fn the_editor_draws_named_frames_when_there_is_no_usage_to_show() {
        let mut app = tabbed_app();
        app.data = None;
        app.key(press(KeyCode::Char('e')));

        let text = screen(&app, 140, 40);

        assert!(text.contains("Spend per hour") && text.contains("Burn-up"));
        assert!(text.contains("cost per hour over the last"), "{text}");
    }

    #[test]
    fn ctrl_c_quits_from_the_editor() {
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));

        app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));

        assert!(app.quit);
    }

    #[test]
    fn the_rename_prompt_and_a_refusal_are_drawn_in_the_editor() {
        let mut app = tabbed_app();
        app.key(press(KeyCode::Char('e')));
        app.key(press(KeyCode::Char('r')));
        let prompt = screen(&app, 100, 30);
        for _ in 0..6 {
            app.key(press(KeyCode::Backspace));
        }
        app.key(press(KeyCode::Enter));
        let refusal = screen(&app, 100, 30);

        assert!(prompt.contains("New name:"), "{prompt}");
        assert!(refusal.contains("A tab needs a name"), "{refusal}");
    }

    #[test]
    fn a_note_replaces_the_footer_hints_until_the_next_key() {
        let mut app = tabbed_app();
        app.note = Some("Layout kept for this run only".into());

        let shown = screen(&app, 140, 30);
        app.key(press(KeyCode::Char('t')));

        assert!(shown.contains("Layout kept for this run only"), "{shown}");
        assert!(app.note.is_none());
    }

    fn eight_panels() -> Vec<PanelId> {
        ALL.iter()
            .copied()
            .filter(|p| !p.is_pinned() && p.has_cell())
            .take(8)
            .collect()
    }

    #[test]
    fn on_a_wide_screen_every_count_from_one_to_eight_shows_every_panel_with_its_rows() {
        // Arrange
        let area = Rect::new(0, 0, 150, 44);
        let ids = eight_panels();

        for n in 1..=8 {
            // Act
            let placed = assert_tiles_body(area, &ids[..n], None);

            // Assert
            assert_eq!(placed.panels.len(), n, "{n} panels");
            assert_eq!(placed.hidden, None, "{n} panels");
            let mut by_row: Vec<u8> = Vec::new();
            let mut last_y = None;
            for (_, r) in &placed.panels {
                if last_y == Some(r.y) {
                    *by_row.last_mut().unwrap() += 1;
                } else {
                    by_row.push(1);
                    last_y = Some(r.y);
                }
            }
            assert_eq!(by_row, auto_rows(n), "{n} panels");
            assert!(placed
                .panels
                .iter()
                .all(|(_, r)| r.height >= MIN_ROW_HEIGHT));
        }
    }

    #[test]
    fn on_the_smallest_screen_a_tab_keeps_the_rows_that_fit_and_names_the_rest() {
        // Arrange
        let area = Rect::new(0, 0, MIN_WIDTH, MIN_HEIGHT);
        let ids = eight_panels();

        // Act
        let shown: Vec<(usize, usize, Option<Hidden>)> = (1..=8)
            .map(|n| {
                let placed = place(area, &ids[..n], None, &[]);
                (n, placed.panels.len(), placed.hidden)
            })
            .collect();

        // Assert
        let fixed = chrome_height(MIN_HEIGHT);
        let body_rows = usize::from((MIN_HEIGHT - fixed) / MIN_ROW_HEIGHT);
        assert_eq!(body_rows, 3);
        for (n, drawn, hidden) in shown {
            let expected: usize = auto_rows(n)
                .iter()
                .take(body_rows)
                .map(|c| usize::from(*c))
                .sum();
            assert_eq!(drawn, expected, "{n} panels");
            assert_eq!(hidden.map_or(0, |h| h.count), n - expected, "{n} panels");
            if let Some(h) = hidden {
                assert_eq!(
                    h.needs_height,
                    fixed + MIN_ROW_HEIGHT * auto_rows(n).len() as u16,
                    "{n} panels"
                );
            }
        }
    }

    #[test]
    fn the_screen_height_a_hidden_note_asks_for_shows_every_panel() {
        // Arrange
        let ids = eight_panels();
        let short = place(Rect::new(0, 0, 100, 24), &ids, None, &[]);

        // Act
        let needs = short.hidden.unwrap().needs_height;
        let tall = place(Rect::new(0, 0, 100, needs), &ids, None, &[]);

        // Assert
        assert_eq!(tall.hidden, None);
        assert_eq!(tall.panels.len(), 8);
    }

    #[test]
    fn rows_chosen_by_hand_give_way_to_fewer_rows_and_a_note_on_a_short_screen() {
        // Arrange
        let area = Rect::new(0, 0, 100, 24);
        let ids = eight_panels();
        let rows = [1, 1, 1, 1, 1, 1, 1, 1];

        // Act
        let placed = place(area, &ids, Some(&rows), &[]);

        // Assert
        assert_eq!(placed.panels.len(), 6);
        assert_eq!(placed.hidden.map(|h| h.count), Some(2));
    }

    #[test]
    fn the_footer_names_the_panels_a_short_screen_hides_and_the_height_that_shows_them() {
        // Arrange
        let mut app = tabbed_app();
        let words: Vec<&str> = eight_panels().iter().map(|p| p.word()).collect();
        app.layout = Layout::parse(&format!("A={};B=live", words.join(","))).unwrap();
        app.go_tab(0);

        // Act
        let short = screen(&app, 80, 24);
        let wide = screen(&app, 150, 24);
        let tall = screen(&app, 100, 44);

        // Assert
        assert!(short.contains("2 hidden, 27 rows"), "{short}");
        assert!(wide.contains("2 panels hidden, 27 rows show all"), "{wide}");
        assert!(!tall.contains("hidden"), "{tall}");
    }

    #[test]
    fn the_retired_projection_word_takes_no_cell_and_draws_nothing() {
        // Arrange
        let area = Rect::new(0, 0, 100, 30);
        let with = [PanelId::Models, PanelId::Breakdown, PanelId::Projection];
        let without = [PanelId::Models, PanelId::Breakdown];

        // Act
        let old = place(area, &with, None, &[]);
        let new = place(area, &without, None, &[]);

        // Assert
        assert_eq!(old.panels, new.panels);
        assert_eq!(old.hidden, None);
    }

    #[test]
    fn a_wide_panel_lines_up_with_the_columns_of_a_row_of_three() {
        let text = "A=live,models:2|spend,tokens,hourly|sessions:2,burnup";
        let layout = Layout::parse(text).unwrap();
        let tab = &layout.tabs[0];
        for width in [TRIPLE_WIDTH, 121, 122, 150, 211] {
            let area = Rect::new(0, 0, width, 50);
            let p = place(area, &tab.panels, tab.rows.as_deref(), &tab.wide).panels;
            let [live, models, spend, tokens, hourly, sessions, burnup] =
                [0, 1, 2, 3, 4, 5, 6].map(|i| p[i].1);
            assert_eq!((live.x, live.width), (spend.x, spend.width), "{width}");
            assert_eq!((models.x, models.right()), (tokens.x, hourly.right()));
            assert_eq!(sessions.right(), tokens.right(), "{width}");
            assert_eq!((burnup.x, burnup.width), (hourly.x, hourly.width));
        }
        let area = Rect::new(0, 0, TRIPLE_WIDTH - 1, 50);
        let p = place(area, &tab.panels, tab.rows.as_deref(), &tab.wide).panels;
        assert!(p[0].1.width.abs_diff(p[1].1.width) <= 1, "halves: {p:?}");
    }

    #[test]
    fn a_row_of_three_wraps_on_a_narrow_screen() {
        let layout = Layout::parse("A=spend,burnup|models,live,hourly").unwrap();
        let tab = &layout.tabs[0];
        let columns = |width| {
            let area = Rect::new(0, 0, width, 40);
            let placed = place(area, &tab.panels, tab.rows.as_deref(), &tab.wide);
            let mut rows: Vec<(u16, usize)> = Vec::new();
            for (_, r) in &placed.panels {
                match rows.last_mut() {
                    Some((y, n)) if *y == r.y => *n += 1,
                    _ => rows.push((r.y, 1)),
                }
            }
            rows.into_iter().map(|(_, n)| n).collect::<Vec<_>>()
        };

        assert_eq!(columns(TRIPLE_WIDTH), [2, 3]);
        assert_eq!(columns(TRIPLE_WIDTH - 1), [2, 2, 1]);
    }

    #[test]
    fn no_filled_row_stays_behind_a_window_on_the_ground_of_the_terminal() {
        let mut app = tabbed_app();
        app.theme = crate::tui::theme::Theme::Dark;
        app.details = true;
        let pal = app.theme.palette(app.depth);
        let mut terminal = Terminal::new(TestBackend::new(140, 40)).unwrap();
        terminal.draw(|f| render(f, &app)).unwrap();
        let screen = terminal.backend().buffer();

        let title: Vec<_> = (0..140).map(|x| screen[(x, 0)].bg).collect();

        assert!(title.iter().all(|bg| *bg == pal.color(pal.bg)), "{title:?}");
    }

    #[test]
    fn a_window_fades_the_screen_behind_it_and_not_itself() {
        // Arrange
        let mut app = tabbed_app();
        let pal = app.theme.palette(app.depth);
        let draw = |app: &App| {
            let mut terminal = Terminal::new(TestBackend::new(140, 40)).unwrap();
            terminal.draw(|f| render(f, app)).unwrap();
            terminal.backend().buffer().clone()
        };
        let open = draw(&app)[(4, 0)].clone();
        app.details = true;

        // Act
        let faded = draw(&app);

        // Assert
        assert_eq!(faded[(4, 0)].symbol(), open.symbol());
        assert_eq!(faded[(4, 0)].fg, pal.behind(open.fg));
        let window = faded
            .content()
            .iter()
            .filter(|c| c.bg == pal.color(pal.surface));
        assert!(window.clone().count() > 0);
        assert!(window.clone().any(|c| c.fg == pal.color(pal.fg)));
    }

    #[test]
    fn the_hourly_panel_charts_the_last_day_with_its_total_at_the_foot() {
        // Arrange
        let mut app = app_with(&[
            UsageEvent {
                timestamp: NOW - 60,
                ..event("opus", "alpha", 1.25)
            },
            UsageEvent {
                timestamp: NOW - 3 * 3600,
                ..event("sonnet", "alpha", 2.0)
            },
        ]);
        app.layout = Layout::parse("A=hourly,models").unwrap();

        // Act
        let text = screen(&app, 120, 30);

        // Assert
        assert!(text.contains("last 24 hours"), "{text}");
        assert!(
            text.contains("total $3.25") && text.contains("peak $2.00 at"),
            "{text}"
        );
    }

    #[test]
    fn the_hourly_panel_says_so_when_the_last_day_is_idle() {
        // Arrange
        let mut app = app_with(&[UsageEvent {
            timestamp: NOW - 3 * 86_400,
            ..event("opus", "alpha", 1.0)
        }]);
        app.layout = Layout::parse("A=hourly,models").unwrap();

        // Act
        let text = screen(&app, 120, 30);

        // Assert
        assert!(text.contains("Spend per hour"), "{text}");
        assert!(text.contains("No usage in the last 24 hours."), "{text}");
    }
}
