// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The six panels: spend and token graphs, the model and project breakdowns,
//! the live sessions and the sessions of the range by day.

use super::app::{App, ProjectsView, SpendView};
use super::chart::{self, Metric, Plot};
use super::data::{Data, DayPoint, Slots};
use super::fmt::{
    compact, duration_ms, fit, money, percent, signed_money, signed_percent, WEEKDAYS,
};
use super::icon::Icon;
use super::layout::PanelId;
use super::sort::{
    self, cost_change, group_rows, group_tokens, pair_rows, session_day_rows, session_list_rows,
    session_rows, Panel, Sort,
};
use super::theme::{Ink, Palette, PaletteExt};
use super::view::{visible_rows, window_start};
use crate::aggregate::date_key;
use crate::period::Change;
use crate::query::{short_id, weekday, ActiveSession, Range, ACTIVE_SECONDS};
use crate::telemetry_db::{Health, ToolStat};
use aekit::tui::ratatui::layout::{Alignment, Constraint, Layout, Rect};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span, Text};
use aekit::tui::ratatui::widgets::{Block, Cell, Paragraph, Row, Table, Wrap};
use aekit::tui::ratatui::Frame;
use aekit::tui::widgets::{self, Fill, Panel as WidgetPanel, Progress};

/// The day number no bar holds, for a chart that marks no day as today.
const NO_DAY: i64 = -1;

/// A session whose last message is newer than this is working right now.
const LIVE_SECONDS: i64 = 120;

/// The mark of a model beside its name.
const SWATCH: &str = "\u{25a0}";
/// Meter cell: filled, and the empty rest. Without color a thin line tells the
/// rest from the filled part.
pub const METER: &str = "\u{2501}";
pub const METER_THIN: &str = "\u{2500}";
/// Cells of the share meter.
const SHARE_CELLS: usize = 12;
/// Inner width from which the Models table shows the previous period too.
const COMPARE_WIDTH: u16 = 68;
/// Inner width from which the Models table shows messages and tokens too.
const MODEL_COUNTS_WIDTH: u16 = 82;

pub(super) fn fg(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

/// The selected row: the theme's selection colors, or reverse video in mono.
fn selected_style(pal: &Palette) -> Style {
    if pal.mono {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
            .fg(pal.color(pal.sel_fg))
            .bg(pal.color(pal.sel_bg))
            .add_modifier(Modifier::BOLD)
    }
}

/// The tag of a panel whose view `v` switches: the key and the view on show.
/// A pinned panel names its view and no key.
fn view_note(pal: &Palette, app: &App, panel: Panel, slot: PanelId) -> Vec<Span<'static>> {
    let (name, pinned) = match panel {
        Panel::Spend => (
            slot.spend_view().unwrap_or(app.spend_view).name(),
            slot.spend_view().is_some(),
        ),
        _ => (
            slot.projects_view().unwrap_or(app.projects_view).name(),
            slot.projects_view().is_some(),
        ),
    };
    let mut note = widgets::dim(pal, name);
    if !pinned {
        let key = fg(pal, pal.hi).add_modifier(Modifier::BOLD);
        note.insert(0, Span::styled("v ", key));
    }
    note
}

/// What parts the pieces of a note in a panel title.
const NOTE_GAP: &str = "  ";

/// The frame of a Breakdown view. Its title names the view, so only a panel
/// that `v` switches carries the view tag.
fn breakdown_block(
    pal: &Palette,
    app: &App,
    area: Rect,
    slot: PanelId,
    title: &str,
    note: Option<String>,
) -> Block<'static> {
    let mut notes = Vec::new();
    if slot.projects_view().is_none() {
        notes.push(view_note(pal, app, Panel::Projects, slot));
    }
    // Each part stands alone, so a narrow panel keeps the source.
    let note = note.unwrap_or_default();
    let parts = note.split(NOTE_GAP).filter(|part| !part.is_empty());
    notes.extend(parts.map(|part| widgets::dim(pal, part)));
    framed(pal, area, title, notes, app.focus_slot() == Some(slot))
}

pub(super) fn num(text: impl Into<String>) -> Cell<'static> {
    Cell::from(Text::from(text.into()).alignment(Alignment::Right))
}

/// One table column. `min_inner` is the inner panel width below which the
/// column is left out, so a narrow terminal keeps the names readable. A label
/// starting with `>` is right aligned, like its numbers.
pub(super) struct Col {
    head: &'static str,
    pub(super) width: Constraint,
    pub(super) min_inner: u16,
    /// The number `Sort` knows the column by, when it is not its place.
    sort: Option<usize>,
}

impl Col {
    const fn sorted_as(mut self, col: usize) -> Col {
        self.sort = Some(col);
        self
    }
}

pub(super) const fn col(head: &'static str, width: Constraint, min_inner: u16) -> Col {
    Col {
        head,
        width,
        min_inner,
        sort: None,
    }
}

/// The header row, quiet, with the sorted column marked by an arrow.
pub(super) fn head(
    pal: &Palette,
    cols: &[Col],
    keep: &[bool],
    sort: Sort,
    sortable: bool,
) -> Row<'static> {
    let cells = cols
        .iter()
        .enumerate()
        .filter(|(i, _)| keep[*i])
        .map(|(i, c)| {
            let (label, right) = match c.head.strip_prefix('>') {
                Some(l) => (l, true),
                None => (c.head, false),
            };
            let mark = match (sortable && sort.col == c.sort.unwrap_or(i), sort.desc) {
                (true, true) => "\u{25bc}",
                (true, false) => "\u{25b2}",
                _ => "",
            };
            let text = format!("{label}{mark}");
            if right {
                num(text)
            } else {
                Cell::from(text)
            }
        });
    Row::new(cells).style(fg(pal, pal.inactive))
}

/// How a table treats its rows.
#[derive(Clone, Copy)]
pub(super) struct Rows {
    /// The sort keys work on it, so the sorted column carries a mark.
    sortable: bool,
}

pub(super) const SORTED: Rows = Rows { sortable: true };
const FIXED: Rows = Rows { sortable: false };

/// Draws a table inside its panel box. `rows` gets the width in cells of every
/// column (0 for a column that is left out) so it can cut text to fit, and
/// returns one cell per column for every row. Only the rows that fit are drawn,
/// scrolled so the selected one is in view.
#[allow(clippy::too_many_arguments)]
pub(super) fn table<'a>(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    pal: &Palette,
    panel: Panel,
    focused: bool,
    block: Block<'static>,
    cols: &[Col],
    options: Rows,
    rows: impl FnOnce(&[usize]) -> Vec<Vec<Cell<'a>>>,
) {
    let inner = block.inner(area).width;
    let keep: Vec<bool> = cols.iter().map(|c| inner >= c.min_inner).collect();
    let constraints: Vec<Constraint> = cols
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(c, _)| c.width)
        .collect();
    // The table spaces columns by one cell inside its border.
    let shown = Layout::horizontal(&constraints)
        .spacing(1)
        .split(Rect::new(0, 0, inner, 1));
    let mut widths = vec![0; cols.len()];
    let mut next = shown.iter();
    for (i, k) in keep.iter().enumerate() {
        if *k {
            widths[i] = next.next().map_or(0, |r| usize::from(r.width));
        }
    }
    let all = rows(&widths);
    let visible = visible_rows(area);
    // Pinned slots of one panel share its selection, so a slot without the
    // focus starts at the top and no slot scrolls past its own rows.
    let selected = if app.focus == panel && !focused {
        0
    } else {
        app.selection(panel).min(all.len().saturating_sub(1))
    };
    let start = window_start(selected, visible);
    let rows: Vec<Row> = all
        .into_iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(i, cells)| {
            let row = Row::new(
                cells
                    .into_iter()
                    .zip(&keep)
                    .filter(|(_, k)| **k)
                    .map(|(c, _)| c),
            );
            if focused && i == selected && app.editor.is_none() {
                row.style(selected_style(pal))
            } else {
                row
            }
        })
        .collect();
    let header = head(pal, cols, &keep, app.sort(panel), options.sortable);
    frame.render_widget(
        Table::new(rows, constraints).header(header).block(block),
        area,
    );
}

pub(super) fn empty(
    frame: &mut Frame,
    area: Rect,
    pal: &Palette,
    block: Block<'static>,
    message: &str,
) {
    frame.render_widget(
        Paragraph::new(message.to_string())
            .style(fg(pal, pal.inactive))
            .wrap(Wrap { trim: true })
            .block(block),
        area,
    );
}

/// A meter filled up to `fraction` in `ink`. Any share above zero shows.
pub(super) fn meter(pal: &Palette, ink: Ink, fraction: f64, width: usize) -> Cell<'static> {
    Cell::from(
        Progress::new(fraction)
            .width(width)
            .fill(Fill::Solid(ink))
            .glyphs(Icon::Wide)
            .min_visible(true)
            .line(pal),
    )
}

/// A panel frame with its notes, focused when `focused`.
pub(super) fn framed(
    pal: &Palette,
    area: Rect,
    title: &str,
    notes: Vec<Vec<Span<'static>>>,
    focused: bool,
) -> Block<'static> {
    notes
        .into_iter()
        .fold(WidgetPanel::new(title), WidgetPanel::note)
        .focused(focused)
        .block(pal, area)
}

/// A cost, the figure a row is read for.
pub(super) fn cost_cell(cost: f64) -> Cell<'static> {
    num(money(cost)).style(Style::default().add_modifier(Modifier::BOLD))
}

/// The days a chart draws. A month in progress stops at today, so its bars are
/// wide; a week keeps the days to come, which cost it no width.
fn charted(data: &Data) -> &[DayPoint] {
    if data.range != Range::CurrentMonth {
        return &data.series;
    }
    let today = crate::tz::day_of(data.now);
    let past = data.series.partition_point(|d| d.day <= today);
    &data.series[..past]
}

/// The chart a panel shows, laid out for its box. The cursor keys use the same
/// layout, so the cursor lands on the bar drawn.
pub fn chart_plot(area: Rect, data: &Data, panel: Panel) -> Plot {
    let metric = match panel {
        Panel::Tokens => Metric::Tokens,
        _ => Metric::Cost,
    };
    Plot::new(area, charted(data), metric)
}

/// The model legend of a stacked chart: a swatch and a short name for each
/// model with a cost in `plot`, the biggest first, as many as fit in `room`,
/// then `+N`.
fn model_legend(pal: &Palette, slots: &Slots, plot: &Plot, room: usize) -> Line<'static> {
    const GAP: &str = "  ";
    let mut spans = Vec::new();
    let mut used = 0;
    let costs = |name: &&String| {
        plot.bars
            .iter()
            .flat_map(|b| &b.models)
            .any(|(model, cost)| model == *name && *cost > 0.0)
    };
    let names: Vec<&String> = slots.order.iter().filter(costs).collect();
    for (i, name) in names.iter().enumerate() {
        let short = short_model(name);
        let left = names.len() - i;
        let gap = if i > 0 { GAP } else { "" };
        let need = gap.len() + 2 + short.chars().count();
        // Keep room for the `+N` unless this is the last one.
        let reserve = if left > 1 {
            GAP.len() + format!("+{left}").len()
        } else {
            0
        };
        if used + need + reserve > room {
            spans.extend(widgets::dim(pal, format!("{gap}+{left}")));
            break;
        }
        spans.push(Span::raw(gap));
        spans.push(swatch(pal, slots.slot(name)));
        spans.extend(widgets::dim(pal, format!(" {short}")));
        used += need;
    }
    Line::from(spans)
}

/// A model's mark: a block in its color, or its pattern without color.
pub fn swatch(pal: &Palette, slot: usize) -> Span<'static> {
    if pal.mono {
        Span::raw(chart::PATTERNS[slot % chart::PATTERNS.len()].to_string())
    } else {
        Span::styled(
            SWATCH,
            Style::default().fg(pal.color(chart::series_ink(pal, slot))),
        )
    }
}

/// Cost per day or tokens per day: a bar chart with a grid, a cursor and one
/// line under it, the legend of a stacked chart or the totals of a plain one.
/// While the cursor is on a bar the note at the top right reads that bar out.
fn chart_panel(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    data: &Data,
    pal: &Palette,
    panel: Panel,
    slot: PanelId,
) {
    let name = match panel {
        Panel::Tokens => "Tokens",
        _ => "Spend",
    };
    let focused = app.focus_slot() == Some(slot);
    let view_tag = (panel == Panel::Spend).then(|| view_note(pal, app, panel, slot));
    if data.series.is_empty() {
        let block = framed(pal, area, name, view_tag.into_iter().collect(), focused);
        return empty(frame, area, pal, block, "No usage in this range.");
    }
    let plot = chart_plot(area, data, panel);
    let title = match plot.layout.per() {
        1 => format!("{name} per day"),
        n => format!("{name} per {n} days"),
    };
    let view = slot.spend_view().unwrap_or(app.spend_view);
    let stacked = panel == Panel::Spend && view == SpendView::ByModel;
    let today = crate::tz::day_of(data.now);
    let cursor = app.cursor.and_then(|day| plot.index_of(day));
    let mut notes = Vec::new();
    match cursor {
        Some(i) => {
            let text = chart::readout_at(&plot, i, today, WidgetPanel::new(&title).note_room(area));
            notes.push(vec![Span::styled(text, fg(pal, pal.title))]);
        }
        None => {
            notes.extend(view_tag);
            // Today charts the last seven days.
            if data.range == Range::Today {
                notes.push(widgets::dim(pal, "last 7 days"));
            }
        }
    }
    frame.render_widget(framed(pal, area, &title, notes, focused), area);
    let view = chart::View {
        stack: stacked.then_some(&data.slots),
        cursor,
        today,
    };
    chart::render(frame.buffer_mut(), &plot, charted(data), &view, pal);
    if let (true, Some(foot)) = (stacked, plot.layout.footer_area()) {
        let legend = model_legend(pal, &data.slots, &plot, usize::from(foot.width));
        frame.render_widget(Paragraph::new(legend), foot);
    }
}

/// Cost per day: a chart, stacked by model, or a table of the days.
pub fn spend(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette, slot: PanelId) {
    match slot.spend_view().unwrap_or(app.spend_view) {
        SpendView::Daily => daily_table(frame, area, app, data, pal, slot),
        _ => chart_panel(frame, area, app, data, pal, Panel::Spend, slot),
    }
}

/// How today is marked: in the accent, and underlined where there is no color.
pub fn today_style(pal: &Palette) -> Style {
    let style = fg(pal, pal.hi).add_modifier(Modifier::BOLD);
    if pal.mono {
        style.add_modifier(Modifier::UNDERLINED)
    } else {
        style
    }
}

pub fn peak_style(pal: &Palette) -> Style {
    fg(pal, pal.warn).add_modifier(Modifier::BOLD)
}

/// One row for each day up to today: date, messages, tokens, cost and the model
/// that cost the most. Today and the peak day are marked.
fn daily_table(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    data: &Data,
    pal: &Palette,
    slot: PanelId,
) {
    let today = crate::tz::day_of(data.now);
    let focused = app.focus_slot() == Some(slot);
    let marks = vec![
        Span::styled("today", today_style(pal)),
        Span::raw(" "),
        Span::styled("peak", peak_style(pal)),
    ];
    let mut notes = Vec::new();
    if slot.spend_view().is_none() {
        notes.push(view_note(pal, app, Panel::Spend, slot));
    }
    notes.push(marks);
    let block = framed(pal, area, "Cost per day", notes, focused);
    let rows = sort::day_rows(&data.series, today, app.sort(Panel::Spend));
    if rows.is_empty() {
        return empty(frame, area, pal, block, "No usage in this range.");
    }
    let peak = rows.iter().map(|d| d.cost_usd).fold(0.0, f64::max);
    let peak_day = rows
        .iter()
        .find(|d| d.cost_usd == peak && peak > 0.0)
        .map(|d| d.day);
    let long = area.width.saturating_sub(2) >= 52;
    let cols = [
        col("date", Constraint::Length(if long { 14 } else { 9 }), 0),
        col(">msgs", Constraint::Length(5), 0),
        col(">tokens", Constraint::Length(7), 0),
        col(">cost", Constraint::Length(9), 0),
        col("top model", Constraint::Fill(1), 40),
    ];
    table(
        frame,
        area,
        app,
        pal,
        Panel::Spend,
        focused,
        block,
        &cols,
        SORTED,
        |w| {
            rows.iter()
                .map(|d| {
                    let date = date_key(d.day);
                    let text = format!(
                        "{} {}",
                        WEEKDAYS[weekday(d.day)],
                        if long { date.as_str() } else { &date[5..] }
                    );
                    let style = if d.day == today {
                        today_style(pal)
                    } else if Some(d.day) == peak_day {
                        peak_style(pal)
                    } else {
                        Style::default()
                    };
                    let top = d
                        .top_model()
                        .map_or(String::new(), |m| short_model(m).to_string());
                    let model = match d.top_model() {
                        Some(m) => Span::styled(
                            fit(&top, w[4]),
                            Style::default()
                                .fg(pal.color(chart::series_ink(pal, data.slots.slot(m)))),
                        ),
                        None => Span::raw(""),
                    };
                    vec![
                        Cell::from(text).style(style),
                        num(d.messages.to_string()),
                        num(compact(d.tokens)),
                        cost_cell(d.cost_usd),
                        Cell::from(Line::from(model)),
                    ]
                })
                .collect()
        },
    );
}

/// Cost per hour over the last 24 hours, with the total and the peak under it.
/// It takes no focus and has no cursor.
pub fn hourly(frame: &mut Frame, area: Rect, data: &Data, pal: &Palette) {
    let notes = vec![widgets::dim(pal, "last 24 hours")];
    let block = framed(pal, area, "Spend per hour", notes, false);
    if data.hours.iter().all(|h| h.messages == 0) {
        return empty(frame, area, pal, block, "No usage in the last 24 hours.");
    }
    let plot = Plot::hourly(area, &data.hours);
    frame.render_widget(block, area);
    let view = chart::View {
        stack: None,
        cursor: None,
        today: NO_DAY,
    };
    chart::render(frame.buffer_mut(), &plot, &data.hours, &view, pal);
}

/// Tokens per day.
pub fn tokens(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    chart_panel(frame, area, app, data, pal, Panel::Tokens, PanelId::Tokens);
}

/// How a change reads in color: more spend is the warning color, less is the
/// live green, and no change is plain. The sign in the text carries it without
/// color.
fn change_style(pal: &Palette, amount: f64) -> Style {
    if amount > 0.0 {
        fg(pal, pal.warn)
    } else if amount < 0.0 {
        fg(pal, pal.live)
    } else {
        Style::default()
    }
}

/// A change cell: its text in the color of its direction.
fn change_cell(pal: &Palette, text: String, amount: f64) -> Cell<'static> {
    num(text).style(change_style(pal, amount))
}

/// Models: the cost of each and its share of the total. A wide panel adds
/// messages and tokens and, for a period, the cost in the previous one and the
/// change, for every model of either period.
pub fn models(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let focused = app.focus == Panel::Models;
    let inner = area
        .width
        .saturating_sub(2 + WidgetPanel::padding(area).left * 2);
    let compared = data.comparison.as_ref().filter(|_| inner >= COMPARE_WIDTH);
    let note = match compared {
        Some(c) => format!("vs {}", c.period.previous_label()),
        None => data.range.label().to_string(),
    };
    let block = framed(pal, area, "Models", vec![widgets::dim(pal, note)], focused);
    let sorted = pair_rows(&data.models, &data.models_before, app.sort(Panel::Models));
    if sorted.is_empty() {
        return empty(frame, area, pal, block, "No usage in this range.");
    }
    let before = if compared.is_some() {
        COMPARE_WIDTH
    } else {
        u16::MAX
    };
    let cols = [
        col("model", Constraint::Fill(1), 0),
        col(">msgs", Constraint::Length(5), MODEL_COUNTS_WIDTH),
        col(">tokens", Constraint::Length(7), MODEL_COUNTS_WIDTH),
        col(">cost", Constraint::Length(9), 0),
        col(">prev", Constraint::Length(9), before),
        col(">change", Constraint::Length(10), before),
        col(">%", Constraint::Length(7), before),
        col("share", Constraint::Length(SHARE_CELLS as u16), 32),
    ];
    let total = data.totals.cost_usd;
    table(
        frame,
        area,
        app,
        pal,
        Panel::Models,
        focused,
        block,
        &cols,
        SORTED,
        |w| {
            sorted
                .iter()
                .map(|p| {
                    let slot = data.slots.slot(&p.key);
                    let delta = cost_change(p);
                    let share = if total > 0.0 {
                        p.current.cost_usd / total
                    } else {
                        0.0
                    };
                    vec![
                        // A swatch in the model's color, as in the stacked chart.
                        Cell::from(Line::from(vec![
                            swatch(pal, slot),
                            Span::raw(format!(
                                " {}",
                                fit(short_model(&p.key), w[0].saturating_sub(2))
                            )),
                        ])),
                        num(p.current.messages.to_string()),
                        num(compact(group_tokens(&p.current))),
                        cost_cell(p.current.cost_usd),
                        num(money(p.previous.cost_usd)),
                        change_cell(pal, signed_money(delta), delta),
                        change_cell(
                            pal,
                            signed_percent(
                                Change::of(p.current.cost_usd, p.previous.cost_usd).percent,
                                p.current.cost_usd > 0.0,
                            ),
                            delta,
                        ),
                        meter(pal, chart::series_ink(pal, slot), share, SHARE_CELLS),
                    ]
                })
                .collect()
        },
    );
}

/// Projects of the period: messages, tokens, cost and share of the total cost.
pub fn projects(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    data: &Data,
    pal: &Palette,
    slot: PanelId,
) {
    match slot.projects_view().unwrap_or(app.projects_view) {
        ProjectsView::Agents => return agents(frame, area, app, data, pal, slot),
        ProjectsView::Skills => return skills(frame, area, app, data, pal, slot),
        ProjectsView::Tools => return tools(frame, area, app, data, pal, slot),
        ProjectsView::Health => return health(frame, area, app, data, pal, slot),
        ProjectsView::Projects => {}
    }
    let block = breakdown_block(pal, app, area, slot, "Projects", None);
    if data.repos.is_empty() {
        return empty(frame, area, pal, block, "No usage in this range.");
    }
    let total_cost = data.totals.cost_usd;
    let sorted = group_rows(&data.repos, app.sort(Panel::Projects));
    let cols = [
        col("name", Constraint::Fill(1), 0),
        col(">msgs", Constraint::Length(5), 0),
        col(">tokens", Constraint::Length(7), 0),
        col(">cost", Constraint::Length(9), 0),
        col("share", Constraint::Length(SHARE_CELLS as u16), 52),
    ];
    table(
        frame,
        area,
        app,
        pal,
        Panel::Projects,
        app.focus_slot() == Some(slot),
        block,
        &cols,
        SORTED,
        |w| {
            sorted
                .iter()
                .map(|g| {
                    let share = if total_cost > 0.0 {
                        g.cost_usd / total_cost
                    } else {
                        0.0
                    };
                    vec![
                        Cell::from(fit(&g.key, w[0])),
                        num(g.messages.to_string()),
                        num(compact(group_tokens(g))),
                        cost_cell(g.cost_usd),
                        meter(pal, pal.hi, share, SHARE_CELLS),
                    ]
                })
                .collect()
        },
    );
}

/// Cost per agent, from telemetry. The transcript totals stay the totals; the
/// note says how much of the spend telemetry covers.
fn agents(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette, slot: PanelId) {
    telemetry_split(frame, area, app, data, pal, slot, Split::Agents);
}

/// Cost per skill, from telemetry. Only requests made while a skill was
/// active carry its name, so the rows are a share of the telemetry cost.
fn skills(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette, slot: PanelId) {
    telemetry_split(frame, area, app, data, pal, slot, Split::Skills);
}

/// Which telemetry split a table shows.
/// A figure a transcript does not hold.
const NOT_KNOWN: &str = "n/a";

#[derive(Clone, Copy)]
enum Split {
    Agents,
    Skills,
}

/// The empty state of a telemetry panel: short lines that name the cause
/// (telemetry off, collector down, or no rows yet) and each command on a line
/// of its own.
fn telemetry_off(app: &App) -> String {
    crate::telemetry_status::empty_panel_lines(app.telemetry).join("\n")
}

/// The empty-state hint that names the `v` key. A pinned panel shows one view
/// and `v` does nothing there, so it gets no hint.
fn switch_hint(slot: PanelId) -> &'static str {
    if slot.projects_view().is_some() {
        ""
    } else {
        " v switches the view."
    }
}

fn telemetry_split(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    data: &Data,
    pal: &Palette,
    slot: PanelId,
    split: Split,
) {
    let (title, label, view) = match split {
        Split::Agents => ("Agents", "agent", &data.agents),
        Split::Skills => ("Skills", "skill", &data.skills),
    };
    let framed = |note| breakdown_block(pal, app, area, slot, title, note);
    if !data.telemetry_rows && view.is_empty() {
        return empty(frame, area, pal, framed(None), &telemetry_off(app));
    }
    if view.is_empty() {
        let text = format!("No {label} activity in this range.{}", switch_hint(slot));
        return empty(frame, area, pal, framed(None), &text);
    }
    let covered = view.coverage(data.totals.cost_usd) * 100.0;
    let live = view.has_telemetry();
    let note = if !live {
        "from transcripts, counts only".to_string()
    } else if view.counted.is_empty() {
        format!("source telemetry{NOTE_GAP}{covered:.0}% of spend")
    } else {
        format!("source telemetry + transcripts{NOTE_GAP}{covered:.0}% of spend")
    };
    let block = framed(Some(note));
    // Without any cost the share is that of the calls.
    let total = if live {
        view.cost_usd
    } else {
        view.rows.iter().map(|g| g.messages as f64).sum()
    };
    let sorted = group_rows(&view.rows, app.sort(Panel::Projects));
    let cols = [
        col(label, Constraint::Fill(1), 0),
        col(">reqs", Constraint::Length(5), 0),
        col(">tokens", Constraint::Length(7), 0),
        col(">cost", Constraint::Length(9), 0),
        col("share", Constraint::Length(SHARE_CELLS as u16), 52),
    ];
    table(
        frame,
        area,
        app,
        pal,
        Panel::Projects,
        app.focus_slot() == Some(slot),
        block,
        &cols,
        SORTED,
        |w| {
            sorted
                .iter()
                .map(|g| {
                    let counted = view.counted.contains(&g.key);
                    let weight = if live { g.cost_usd } else { g.messages as f64 };
                    let share = if total > 0.0 { weight / total } else { 0.0 };
                    // The mark the Tools panel gives a count from transcripts.
                    let mark = if live && counted { "~" } else { "" };
                    let figure = |known: String| {
                        num(if counted {
                            NOT_KNOWN.to_string()
                        } else {
                            known
                        })
                    };
                    vec![
                        Cell::from(fit(&g.key, w[0])),
                        num(format!("{}{mark}", g.messages)),
                        figure(compact(group_tokens(g))),
                        figure(money(g.cost_usd)),
                        meter(pal, pal.hi, share, SHARE_CELLS),
                    ]
                })
                .collect()
        },
    );
}

/// Rows in the health view: the figures listed in `health`.
pub const HEALTH_ROWS: usize = 9;
/// The width inside the border from which the figures of the period before fit
/// beside whole names.
const HEALTH_BEFORE_WIDTH: u16 = 50;

/// The title note of a telemetry view: its source and, for a period, the
/// span it is compared with.
fn telemetry_note(data: &Data) -> String {
    note_with_source(data, "source telemetry")
}

/// The Tools title note. Its source depends on the rows: live ones, transcript
/// counts, or both.
fn tools_note(data: &Data) -> String {
    let tools = &data.health.tools;
    let transcript = tools.iter().any(|t| t.transcript_calls > 0);
    let live = tools.iter().any(|t| t.calls > t.transcript_calls);
    let source = match (live, transcript) {
        (true, true) => "source telemetry + transcripts",
        (false, true) => "source transcripts",
        _ => "source telemetry",
    };
    note_with_source(data, source)
}

/// The Health title note. The tool errors count transcript calls too, beside
/// figures that only telemetry has.
fn health_note(data: &Data) -> String {
    let tools = &data.health.tools;
    if tools
        .iter()
        .any(|t| t.transcript_calls > 0 && t.has_outcome())
    {
        note_with_source(data, "source telemetry + transcripts")
    } else {
        telemetry_note(data)
    }
}

/// The failed calls of all `tools`, with their share of the calls whose
/// outcome is known.
fn tool_errors(tools: &[ToolStat]) -> (f64, String) {
    let failures: u64 = tools.iter().map(|t| t.failures).sum();
    let outcomes: u64 = tools.iter().map(|t| t.outcomes).sum();
    let rate = failures as f64 / outcomes.max(1) as f64;
    (failures as f64, counted(failures, rate))
}

fn note_with_source(data: &Data, source: &str) -> String {
    match &data.comparison {
        Some(c) => format!("{source}{NOTE_GAP}vs {}", c.period.previous_label()),
        None => source.to_string(),
    }
}

/// Latency and error rate per tool, from telemetry. For a period each tool
/// also shows its average latency in the previous span and the change.
fn tools(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette, slot: PanelId) {
    let framed = |note| breakdown_block(pal, app, area, slot, "Tools", note);
    // Transcript counts fill days the collector missed, so tool rows show
    // even when the range has no live telemetry.
    if data.health.tools.is_empty() {
        if !data.telemetry_rows {
            return empty(frame, area, pal, framed(None), &telemetry_off(app));
        }
        return empty(
            frame,
            area,
            pal,
            framed(None),
            &format!("No tool calls in this range.{}", switch_hint(slot)),
        );
    }
    let block = framed(Some(tools_note(data)));
    let compared = data.comparison.is_some();
    // The comparison columns only exist for a period, and only when wide.
    let min = if compared { 46 } else { u16::MAX };
    let cols = [
        col("tool", Constraint::Fill(1), 0),
        col(">calls", Constraint::Length(6), 0),
        col(">err", Constraint::Length(5), 0),
        col(">avg", Constraint::Length(7), 0),
        col(">max", Constraint::Length(7), 70),
        col(">prev", Constraint::Length(7), min),
        col(">change", Constraint::Length(8), min),
    ];
    let before: std::collections::BTreeMap<&str, &ToolStat> = data
        .health
        .tools_before
        .iter()
        .map(|t| (t.name.as_str(), t))
        .collect();
    table(
        frame,
        area,
        app,
        pal,
        Panel::Projects,
        app.focus_slot() == Some(slot),
        block,
        &cols,
        FIXED,
        |w| {
            data.health
                .tools
                .iter()
                .map(|t| {
                    let rate_style = if t.failures > 0 {
                        fg(pal, pal.warn)
                    } else {
                        Style::default()
                    };
                    // `~` marks a count that includes transcript calls, which
                    // carry no time. An unknown figure shows `-`.
                    let calls = if t.transcript_calls > 0 {
                        format!("{}~", t.calls)
                    } else {
                        t.calls.to_string()
                    };
                    let or_dash = |known: bool, text: String| if known { text } else { "-".into() };
                    let mut cells = vec![
                        Cell::from(fit(&t.name, w[0])),
                        num(calls),
                        num(or_dash(t.has_outcome(), percent(t.error_rate()))).style(rate_style),
                        num(or_dash(t.has_duration(), duration_ms(t.avg_ms()))),
                        num(or_dash(t.has_duration(), duration_ms(t.max_ms as f64))),
                    ];
                    match before.get(t.name.as_str()) {
                        Some(p) if !(t.has_duration() && p.has_duration()) => {
                            cells.push(num("-").style(Style::default()));
                            cells.push(change_cell(pal, "-".to_string(), 0.0));
                        }
                        Some(p) => {
                            let delta = t.avg_ms() - p.avg_ms();
                            let pct = Change::of(t.avg_ms(), p.avg_ms()).percent;
                            cells.push(num(duration_ms(p.avg_ms())).style(Style::default()));
                            cells.push(change_cell(pal, signed_percent(pct, t.calls > 0), delta));
                        }
                        None => {
                            let change = if t.has_duration() { "new" } else { "-" };
                            cells.push(num("-").style(Style::default()));
                            cells.push(change_cell(pal, change.to_string(), 0.0));
                        }
                    }
                    cells
                })
                .collect()
        },
    );
}

/// One figure of the health view. `better_up` says a rise is good news (cache
/// hit rate), else a rise is a warning.
struct Figure {
    name: &'static str,
    now: f64,
    before: Option<f64>,
    now_text: String,
    before_text: Option<String>,
    better_up: bool,
}

/// A count with its rate beside it: `6 (2.9%)`.
fn counted(count: u64, rate: f64) -> String {
    format!("{count} ({})", percent(rate))
}

/// The figures of the health view, the ones that tell something is wrong
/// first. Only a few rows fit in a small terminal and the table scrolls.
fn figures(data: &Data) -> Vec<Figure> {
    let h = &data.health;
    let active = h.now.active_ms > 0 || h.before.as_ref().is_some_and(|b| b.active_ms > 0);
    let hit = |t: &crate::query::Totals| {
        let all = t.input_tokens + t.cache_creation_tokens + t.cache_read_tokens;
        if all == 0 {
            0.0
        } else {
            t.cache_read_tokens as f64 / all as f64
        }
    };
    let figure = |name, better_up, f: &dyn Fn(&Health) -> (f64, String)| {
        let (now, now_text) = f(&h.now);
        let before = h.before.as_ref().map(f);
        Figure {
            name,
            now,
            before: before.as_ref().map(|b| b.0),
            now_text,
            before_text: before.map(|b| b.1),
            better_up,
        }
    };
    let (errors, errors_text) = tool_errors(&data.health.tools);
    let errors_before = h.before.as_ref().map(|_| tool_errors(&h.tools_before));
    let cache = data.comparison.as_ref().map(|c| hit(&c.previous));
    vec![
        figure("API errors", false, &|h| {
            (h.errors as f64, counted(h.errors, h.api_error_rate()))
        }),
        figure("Retries", false, &|h| {
            (h.retried as f64, h.retried.to_string())
        }),
        Figure {
            name: "Tool errors",
            now: errors,
            before: errors_before.as_ref().map(|b| b.0),
            now_text: errors_text,
            before_text: errors_before.map(|b| b.1),
            better_up: false,
        },
        // Claude Code's own active time when it was collected, else the
        // floor made of API and tool time.
        if active {
            figure("Active time", true, &|h| {
                (h.active_ms as f64, duration_ms(h.active_ms as f64))
            })
        } else {
            figure("Busy time", true, &|h| {
                (h.busy_ms() as f64, duration_ms(h.busy_ms() as f64))
            })
        },
        Figure {
            name: "Cache hit (transcripts)",
            now: hit(&data.totals),
            before: cache,
            now_text: percent(hit(&data.totals)),
            before_text: cache.map(percent),
            better_up: true,
        },
        figure("API requests", true, &|h| {
            (h.requests as f64, compact(h.requests))
        }),
        figure("Lines changed", true, &|h| {
            (h.lines_changed as f64, compact(h.lines_changed))
        }),
        figure("Commits", true, &|h| (h.commits as f64, compact(h.commits))),
        figure("Pull requests", true, &|h| {
            (h.pull_requests as f64, compact(h.pull_requests))
        }),
    ]
}

/// API errors, retries, tool errors, busy time and cache hit rate for the
/// range against the previous span, from telemetry. The cache hit rate comes
/// from transcripts, so it stays available without telemetry.
fn health(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette, slot: PanelId) {
    let framed = |note| breakdown_block(pal, app, area, slot, "Health", note);
    if !data.telemetry_rows {
        return empty(frame, area, pal, framed(None), &telemetry_off(app));
    }
    let block = framed(Some(health_note(data)));
    // Without a period to compare with, both columns stay out at every width.
    let from = |inner| {
        if data.health.before.is_some() {
            inner
        } else {
            u16::MAX
        }
    };
    let cols = [
        col("figure", Constraint::Fill(1), 0),
        col(">now", Constraint::Length(12), 0),
        col(">before", Constraint::Length(12), from(HEALTH_BEFORE_WIDTH)),
        col(">change", Constraint::Length(8), from(0)),
    ];
    let rows = figures(data);
    debug_assert_eq!(rows.len(), HEALTH_ROWS);
    table(
        frame,
        area,
        app,
        pal,
        Panel::Projects,
        app.focus_slot() == Some(slot),
        block,
        &cols,
        FIXED,
        |w| {
            rows.iter()
                .map(|f| {
                    let mut cells = vec![Cell::from(fit(f.name, w[0])), num(f.now_text.clone())];
                    if let (Some(b), Some(text)) = (f.before, &f.before_text) {
                        let delta = f.now - b;
                        let pct = Change::of(f.now, b).percent;
                        // A rise reads as a warning unless a rise is the good news.
                        let tone = if f.better_up { -delta } else { delta };
                        cells.push(num(text.clone()).style(Style::default()));
                        cells.push(change_cell(pal, signed_percent(pct, f.now > 0.0), tone));
                    }
                    cells
                })
                .collect()
        },
    );
}

/// `45s`, `7m`, `2h`.
pub(super) fn age(seconds: i64) -> String {
    match seconds.max(0) {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h", s / 3600),
    }
}

/// A model name without the vendor prefix, which every row shares.
pub(super) fn short_model(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

fn is_live(now: i64, s: &ActiveSession) -> bool {
    now - s.last < LIVE_SECONDS
}

/// `1 live, 2 idle`: the sessions that work right now and the other active ones.
fn live_counts(data: &Data) -> String {
    let active = &data.live.active;
    let working = active.iter().filter(|s| is_live(data.now, s)).count();
    format!("{working} live, {} idle", active.len() - working)
}

/// Sessions with a message in the last 15 minutes: a filled mark for one that
/// works right now, a hollow one for the rest.
pub fn live(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let live = &data.live;
    let focused = app.focus == Panel::Live;
    let block = framed(
        pal,
        area,
        "Live sessions",
        vec![widgets::dim(pal, live_counts(data))],
        focused,
    );
    if live.active.is_empty() {
        let minutes = ACTIVE_SECONDS / 60;
        let text = format!("No session has sent a message in the last {minutes} minutes.");
        return empty(frame, area, pal, block, &text);
    }
    let cols = [
        col("", Constraint::Length(1), 0),
        col("project", Constraint::Fill(1), 0),
        col("model", Constraint::Fill(1), 0),
        col(">msgs", Constraint::Length(5), 46),
        col(">idle", Constraint::Length(5), 0).sorted_as(5),
        col(">cost", Constraint::Length(8), 0).sorted_as(4),
    ];
    let rows = session_rows(&live.active, app.sort(Panel::Live));
    let quiet = fg(pal, pal.inactive);
    table(
        frame,
        area,
        app,
        pal,
        Panel::Live,
        focused,
        block,
        &cols,
        SORTED,
        |w| {
            rows.iter()
                .map(|s| {
                    let working = is_live(data.now, s);
                    let (mark, project) = if working {
                        (
                            fg(pal, pal.live),
                            Style::default().add_modifier(Modifier::BOLD),
                        )
                    } else {
                        (quiet, Style::default())
                    };
                    vec![
                        Cell::from(session_mark(app.icon, working)).style(mark),
                        Cell::from(fit(&s.repo, w[1])).style(project),
                        Cell::from(fit(short_model(&s.model), w[2])).style(quiet),
                        num(s.messages.to_string()).style(quiet),
                        num(age(data.now - s.last)).style(quiet),
                        cost_cell(s.cost_usd),
                    ]
                })
                .collect()
        },
    );
}

fn session_mark(icon: Icon, working: bool) -> &'static str {
    match (icon, working) {
        (Icon::Off, true) => "*",
        (Icon::Off, false) => "-",
        (_, true) => "\u{25cf}",
        (_, false) => "\u{25cb}",
    }
}

/// The active sessions, then the others of the range by day, each with only its
/// project and its totals. The details panel has the rest.
pub fn session_list(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let focused = app.focus == Panel::SessionList;
    let mut notes = vec![widgets::dim(pal, data.range.label())];
    if !data.live.active.is_empty() {
        notes.push(widgets::dim(pal, live_counts(data)));
    }
    let block = framed(pal, area, "Sessions", notes, focused);
    if data.session_list.is_empty() {
        return empty(frame, area, pal, block, "No sessions in this range.");
    }
    let cols = [
        col("last", Constraint::Length(9), 0),
        col("project", Constraint::Fill(1), 0),
        col(">tokens", Constraint::Length(7), 0),
        col(">cost", Constraint::Length(9), 0),
    ];
    let rows = session_list_rows(&data.session_list, app.sort(Panel::SessionList));
    let today = crate::tz::day_of(data.now);
    let quiet = fg(pal, pal.inactive);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    table(
        frame,
        area,
        app,
        pal,
        Panel::SessionList,
        focused,
        block,
        &cols,
        SORTED,
        |w| {
            rows.iter()
                .enumerate()
                .map(|(i, s)| {
                    let day = crate::tz::day_of(s.last);
                    let before = i.checked_sub(1).map(|b| rows[b]);
                    let same_day =
                        before.is_some_and(|b| !b.active && crate::tz::day_of(b.last) == day);
                    let working = data.now - s.last < LIVE_SECONDS;
                    let (when, project) = if s.active {
                        let mark = session_mark(app.icon, working);
                        let (word, ink) = if working {
                            ("live", fg(pal, pal.live))
                        } else {
                            ("idle", quiet)
                        };
                        let project = if working { bold } else { Style::default() };
                        (Cell::from(format!("{mark} {word}")).style(ink), project)
                    } else if same_day {
                        (Cell::from(""), Style::default())
                    } else {
                        let text = if day == today {
                            "today".to_string()
                        } else {
                            format!("{} {}", WEEKDAYS[weekday(day)], &date_key(day)[5..])
                        };
                        (Cell::from(text).style(quiet), Style::default())
                    };
                    vec![
                        when,
                        Cell::from(fit(&s.repo, w[1])).style(project),
                        num(compact(s.tokens)).style(quiet),
                        cost_cell(s.cost_usd),
                    ]
                })
                .collect()
        },
    );
}

/// Every session of the range, grouped by day (newest first): the day
/// on the first row of its group, then the short session id, project, main
/// model, messages, tokens and cost of that day.
pub fn sessions(frame: &mut Frame, area: Rect, app: &App, data: &Data, pal: &Palette) {
    let focused = app.focus == Panel::Sessions;
    let mut notes = vec![widgets::dim(pal, data.range.label())];
    let live = &data.live.active;
    if !live.is_empty() {
        notes.push(widgets::dim(pal, live_counts(data)));
    }
    let block = framed(pal, area, "Sessions per day", notes, focused);
    if data.sessions.is_empty() {
        return empty(frame, area, pal, block, "No sessions in this range.");
    }
    let long = area.width.saturating_sub(2) >= 56;
    let cols = [
        col("day", Constraint::Length(if long { 9 } else { 5 }), 0),
        col("session", Constraint::Length(10), 0),
        col("project", Constraint::Fill(1), 0),
        col("model", Constraint::Fill(1), 0),
        col(">msgs", Constraint::Length(5), 64),
        col(">tokens", Constraint::Length(7), 64),
        col(">cost", Constraint::Length(8), 0),
    ];
    let rows = session_day_rows(&data.sessions, app.sort(Panel::Sessions));
    let today = crate::tz::day_of(data.now);
    table(
        frame,
        area,
        app,
        pal,
        Panel::Sessions,
        app.focus == Panel::Sessions,
        block,
        &cols,
        SORTED,
        |w| {
            rows.iter()
                .enumerate()
                .map(|(i, s)| {
                    let first_of_day = i == 0 || rows[i - 1].day != s.day;
                    let day = if !first_of_day {
                        Cell::from("")
                    } else {
                        let date = date_key(s.day);
                        let text = if long {
                            format!("{} {}", WEEKDAYS[weekday(s.day)], &date[5..])
                        } else {
                            date[5..].to_string()
                        };
                        let style = if s.day == today {
                            today_style(pal)
                        } else {
                            Style::default().add_modifier(Modifier::BOLD)
                        };
                        Cell::from(text).style(style)
                    };
                    // The newest day of a session that is still active.
                    let active = live
                        .iter()
                        .find(|a| a.id == s.id && crate::tz::day_of(a.last) == s.day);
                    let mark = match active.map(|a| is_live(data.now, a)) {
                        Some(working) => Span::styled(
                            format!("{} ", session_mark(app.icon, working)),
                            fg(pal, if working { pal.live } else { pal.inactive }),
                        ),
                        None => Span::raw("  "),
                    };
                    vec![
                        day,
                        Cell::from(Line::from(vec![mark, Span::raw(short_id(&s.id))])),
                        Cell::from(fit(&s.repo, w[2])),
                        Cell::from(fit(short_model(&s.model), w[3])),
                        num(s.messages.to_string()),
                        num(compact(s.tokens)),
                        cost_cell(s.cost_usd),
                    ]
                })
                .collect()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_meter_fills_in_proportion_and_clamps() {
        let pal = super::super::theme::Theme::Mono.palette(Default::default());
        let text = |f: f64, w: usize| {
            let cell = meter(&pal, pal.hi, f, w);
            format!("{cell:?}")
        };
        assert_eq!(text(0.5, 4).matches(METER).count(), 2);
        assert_eq!(text(2.0, 2).matches(METER).count(), 2);
        assert_eq!(text(-1.0, 2).matches(METER_THIN).count(), 2);
        assert_eq!(text(0.01, 4).matches(METER).count(), 1);
    }

    #[test]
    fn short_model_drops_the_vendor_prefix_only() {
        assert_eq!(short_model("claude-opus-5"), "opus-5");
        assert_eq!(short_model("gpt-5-codex"), "gpt-5-codex");
    }

    #[test]
    fn age_picks_the_largest_unit() {
        assert_eq!(age(45), "45s");
        assert_eq!(age(7 * 60), "7m");
        assert_eq!(age(2 * 3600 + 5), "2h");
        assert_eq!(age(-3), "0s");
    }

    type DrawFn = fn(&mut Frame, Rect, &App, &Data, &Palette, PanelId);

    fn empty_breakdown(slot: PanelId, draw: DrawFn) -> String {
        use aekit::tui::ratatui::backend::TestBackend;
        use aekit::tui::ratatui::Terminal;
        let mut app = App::new(crate::query::Range::All);
        let mut data = Data::build(
            &[],
            Default::default(),
            1_788_400_000,
            crate::query::Range::All,
            "",
        );
        data.telemetry_rows = true;
        app.data = Some(data.clone());
        let pal = super::super::theme::Theme::Mono.palette(Default::default());
        let mut terminal = Terminal::new(TestBackend::new(80, 6)).unwrap();
        terminal
            .draw(|f| draw(f, f.area(), &app, &data, &pal, slot))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..6)
            .map(|y| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_pinned_breakdown_panel_does_not_hint_at_the_v_key_when_empty() {
        let cases: [(PanelId, DrawFn); 4] = [
            (PanelId::BreakdownAgents, agents),
            (PanelId::BreakdownSkills, skills),
            (PanelId::BreakdownTools, tools),
            (PanelId::BreakdownHealth, health),
        ];
        for (slot, draw) in cases {
            let text = empty_breakdown(slot, draw);
            if slot != PanelId::BreakdownHealth {
                assert!(text.contains("in this range"), "{slot:?}: {text}");
            }
            assert!(!text.contains("switches"), "{slot:?}: {text}");
        }
    }

    #[test]
    fn the_unpinned_agents_and_tools_views_keep_the_v_hint_when_empty() {
        for draw in [agents, tools] {
            let text = empty_breakdown(PanelId::Breakdown, draw);
            assert!(text.contains("v switches the view."), "{text}");
        }
    }
}
