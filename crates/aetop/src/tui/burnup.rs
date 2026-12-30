// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Burn-up panel: how much of one limit is used over its period as filled
//! columns, a dotted projection to the period end, horizontal lines at 50, 80
//! and 100 percent of the limit, and markers where those are crossed. A dollar
//! limit follows the local cost per day. A percent window follows the
//! readings, or a straight line when there are none. Every line has its own
//! glyph, so the chart reads the same without color. Where the terminal can
//! show Braille the plot is drawn as dots, four times as fine vertically; the
//! solid glyphs stay as the fallback. The panel is a chart at every size and
//! with no data, when only the scale and the limit lines show. In a short
//! panel the lines under the plot go first: the rate limits, the legend, the
//! crossings, then the dates.

use super::data::Data;
use super::dots::{line_dots, DotGrid, DOT_COLS};
use super::fmt::{axis_money, fit, month_day, WEEKDAYS};
use super::icon::Icon;
use super::theme::{Ink, Palette, PaletteExt};
use crate::burnup::Basis;
use crate::burnup::Burnup;
use crate::limits::{CrossState, LimitPeriod, Unit};
use crate::query::weekday;
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::style::Style;
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::{Padding, Paragraph};
use aekit::tui::ratatui::Frame;
use aekit::tui::widgets::{self, Panel};

/// The plot rows that must stay before the dates and the crossings get a line.
const MIN_PLOT_ROWS: usize = 3;
/// The plot rows that must stay before the legend, then the rate limits, get a line.
const LEGEND_PLOT_ROWS: usize = 4;
const RATE_PLOT_ROWS: usize = 5;
/// The date axis under the plot.
const AXIS_ROWS: usize = 1;
/// Columns left of the plot for the dollar labels.
const GUTTER: usize = 7;
/// The fewest plot columns left beside the labels. A narrower panel drops them.
const MIN_PLOT_COLS: usize = 12;
/// The plot reaches this far above the highest value.
const HEADROOM: f64 = 1.05;
/// The thresholds drawn, in percent of the limit.
pub(super) const NEAR: f64 = 80.0;
pub(super) const PERCENT: f64 = 100.0;
/// The share of the limit that gets a label between zero and the limit.
pub(super) const HALF_SHARE: f64 = 0.5;
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_WEEK: i64 = 7 * SECONDS_PER_DAY;
/// The reference lines set one dot in this many.
pub(super) const NEAR_STEP: usize = 2;
pub(super) const HALF_STEP: usize = 4;
/// The projection keeps one dot in this many along its path.
const PROJECTION_STEP: usize = 2;
/// The glyph in the legend for the used area drawn as dots.
const DOT_ACTUAL: char = '\u{28ff}';

const ACTUAL: char = '\u{2588}';
const PROJECTION: char = '\u{00b7}';
const HALF_LINE: char = '\u{2504}';
const NEAR_LINE: char = '\u{2508}';
const LIMIT_LINE: char = '\u{2501}';
const BILLED: char = '\u{25c6}';
const MARKER: char = '\u{25b2}';
const RATE_LIMITED: char = '\u{00d7}';

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Empty,
    Actual,
    Projection,
    Half,
    Near,
    Limit,
    Billed,
    Marker,
    /// A crossing marker inside the used area, drawn on the fill so it does not
    /// look like a gap in it.
    MarkerOnFill,
    RateLimited,
}

impl Role {
    fn glyph(self) -> char {
        match self {
            Role::Empty => ' ',
            Role::Actual => ACTUAL,
            Role::Projection => PROJECTION,
            Role::Half => HALF_LINE,
            Role::Near => NEAR_LINE,
            Role::Limit => LIMIT_LINE,
            Role::Billed => BILLED,
            Role::Marker | Role::MarkerOnFill => MARKER,
            Role::RateLimited => RATE_LIMITED,
        }
    }

    fn ink(self, pal: &Palette) -> Ink {
        match self {
            Role::Empty | Role::Half | Role::Near => pal.inactive,
            Role::Actual => pal.live,
            Role::Projection => pal.warn,
            Role::Limit | Role::RateLimited => pal.error,
            Role::Billed => pal.hi,
            Role::Marker | Role::MarkerOnFill => pal.title,
        }
    }
}

/// The marker's style over a fill of `under`. Without color the glyph alone
/// has to show.
fn on_fill(pal: &Palette, under: Ink) -> Style {
    let marker = style(pal, Role::Marker.ink(pal));
    if pal.mono {
        marker
    } else {
        marker.bg(pal.color(under))
    }
}

/// An axis label in the unit of the chart.
fn axis(b: &Burnup, value: f64) -> String {
    match b.unit {
        Unit::Dollars => axis_money(value),
        Unit::Percent => format!("{value:.0}%"),
    }
}

/// What the chart is of, for the title. It names the zone of its days when
/// that is not the one the rest of the screen uses.
fn subject(b: &Burnup) -> String {
    let what = match (b.limit, b.period) {
        (None, _) => "spend, no limit",
        (_, LimitPeriod::FiveHour) => "5 hour limit",
        (_, LimitPeriod::SevenDay) => "weekly limit",
        (_, LimitPeriod::Daily) => "daily budget",
        (_, LimitPeriod::Weekly) => "weekly budget",
        (_, LimitPeriod::Monthly) => "monthly budget",
    };
    match b.zone.label() {
        zone if zone == crate::tz::label() => what.to_string(),
        zone => format!("{what}, {zone}"),
    }
}

/// A chart with a scale and limit lines and nothing used, for when no burn-up
/// is known.
fn empty_chart() -> Burnup {
    Burnup {
        unit: Unit::Percent,
        period: LimitPeriod::SevenDay,
        start: 0,
        end: 1,
        now: -1,
        zone: crate::tz::Zone::Utc,
        basis: Basis::Readings,
        points: Vec::new(),
        actual: Vec::new(),
        total: 0.0,
        projected_end: None,
        limit: Some(PERCENT),
        billed: None,
        crossings: Vec::new(),
        rate_limited: Vec::new(),
    }
}

/// The scale and size of one plot.
struct Plot {
    width: usize,
    height: usize,
    top: f64,
}

impl Plot {
    fn new(b: &Burnup, width: usize, height: usize) -> Plot {
        // A steep projection leaves through the top, so it does not flatten what
        // is used so far. With no limit the projection is part of the scale.
        let top = [
            b.limit,
            b.projected_end.filter(|_| b.limit.is_none()),
            Some(b.total),
            b.billed.map(|(_, usd)| usd),
        ]
        .into_iter()
        .flatten()
        .fold(0.0, f64::max)
            * HEADROOM;
        Plot {
            width,
            height,
            top: if top > 0.0 { top } else { 1.0 },
        }
    }

    /// The row of `usd`, the top row being 0.
    fn row(&self, usd: f64) -> usize {
        let from_bottom = (usd / self.top * (self.height - 1) as f64).round().max(0.0) as usize;
        (self.height - 1).saturating_sub(from_bottom.min(self.height - 1))
    }

    fn col(&self, b: &Burnup, at: i64) -> usize {
        let share = (at - b.start) as f64 / (b.end - b.start) as f64;
        ((share * (self.width - 1) as f64).round().max(0.0) as usize).min(self.width - 1)
    }

    fn time(&self, b: &Burnup, col: usize) -> i64 {
        b.start + ((b.end - b.start) as f64 * col as f64 / (self.width - 1) as f64) as i64
    }
}

/// The plot as rows of roles, top row first.
fn cells(b: &Burnup, plot: &Plot) -> Vec<Vec<Role>> {
    let mut grid = vec![vec![Role::Empty; plot.width]; plot.height];
    let times: Vec<i64> = (0..plot.width).map(|col| plot.time(b, col)).collect();
    for (col, at) in times.iter().enumerate().filter(|(_, at)| **at <= b.now) {
        if let Some(v) = value_at(b, *at) {
            for row in grid.iter_mut().skip(plot.row(v)) {
                row[col] = Role::Actual;
            }
        }
    }
    for (pct, value) in b.cutoffs() {
        let role = if pct >= PERCENT {
            Role::Limit
        } else if pct >= NEAR {
            Role::Near
        } else {
            Role::Half
        };
        // A line crosses the used area without erasing it.
        for cell in grid[plot.row(value)]
            .iter_mut()
            .filter(|cell| **cell == Role::Empty)
        {
            *cell = role;
        }
    }
    for (col, at) in times.iter().enumerate().filter(|(_, at)| **at > b.now) {
        if let Some(v) = b.projected_at(*at).filter(|v| *v <= plot.top) {
            grid[plot.row(v)][col] = Role::Projection;
        }
    }
    if let Some(limit) = b.limit {
        for c in &b.crossings {
            if let CrossState::Crossed { at } | CrossState::Projected { at } = c.state {
                let cell = &mut grid[plot.row(limit * c.pct / PERCENT)][plot.col(b, at)];
                *cell = if *cell == Role::Actual {
                    Role::MarkerOnFill
                } else {
                    Role::Marker
                };
            }
        }
    }
    if let Some((at, usd)) = b.billed {
        grid[plot.row(usd)][plot.col(b, at)] = Role::Billed;
    }
    for at in &b.rate_limited {
        let used = value_at(b, *at).unwrap_or(0.0);
        grid[plot.row(used)][plot.col(b, *at)] = Role::RateLimited;
    }
    grid
}

/// What is used at `at`: the day's total for a dollar limit, the line
/// between the points for a percent window. `None` before the first point.
fn value_at(b: &Burnup, at: i64) -> Option<f64> {
    if b.basis == Basis::Daily {
        let day = (b.zone.day_of(at) - b.zone.day_of(b.start)).max(0) as usize;
        return b.actual.get(day).copied();
    }
    let next = b.points.iter().position(|(t, _)| *t > at);
    match next {
        None => b.points.last().map(|(_, v)| *v),
        Some(0) => None,
        Some(i) => Some(smooth_between(&b.points, i, at)),
    }
}

/// The monotone cubic (Fritsch-Carlson) curve between `points[i - 1]` and
/// `points[i]` at `at`. It passes through every point and never dips or
/// overshoots, so used capacity stays non-decreasing and the line has no
/// corners at the readings.
fn smooth_between(points: &[(i64, f64)], i: usize, at: i64) -> f64 {
    let (t0, v0) = points[i - 1];
    let (t1, v1) = points[i];
    let width = (t1 - t0) as f64;
    let slope = |a: usize, b: usize| {
        (points[b].1 - points[a].1) / (points[b].0 - points[a].0).max(1) as f64
    };
    let tangent = |k: usize| {
        if k == 0 || k + 1 == points.len() {
            return if k == 0 { slope(0, 1) } else { slope(k - 1, k) };
        }
        let (before, after) = (slope(k - 1, k), slope(k, k + 1));
        if before * after <= 0.0 {
            0.0
        } else {
            2.0 * before * after / (before + after)
        }
    };
    let secant = slope(i - 1, i);
    let limit = |m: f64| {
        if secant == 0.0 {
            0.0
        } else {
            m.clamp(0.0, 3.0 * secant.abs()) * secant.signum()
        }
    };
    let (m0, m1) = (limit(tangent(i - 1).abs()), limit(tangent(i).abs()));
    let s = (at - t0) as f64 / width;
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0
        + (s3 - 2.0 * s2 + s) * width * m0
        + (-2.0 * s3 + 3.0 * s2) * v1
        + (s3 - s2) * width * m1
}

/// The date of a second as the axis shows it, `Dec 21`, or `HH:MM` for a
/// window of a day or less, in the zone of the chart.
fn axis_date(b: &Burnup, at: i64) -> String {
    let iso = b.zone.iso(at);
    if within_a_day(b) {
        iso[11..16].to_string()
    } else {
        month_day(&iso)
    }
}

fn within_a_day(b: &Burnup) -> bool {
    b.unit == Unit::Percent && b.end - b.start <= SECONDS_PER_DAY
}

/// The shortest name of a second in the period: `14:05` in a window of a day,
/// `Fri` in a week, `Dec 21` in a longer one.
fn short(b: &Burnup, at: i64) -> String {
    if !within_a_day(b) && b.end - b.start <= SECONDS_PER_WEEK {
        WEEKDAYS[weekday(b.zone.day_of(at))].to_string()
    } else {
        axis_date(b, at)
    }
}

/// `Fri 14:05` for a percent window longer than a day. Dollars add up by the
/// day, so they have no time.
fn moment(b: &Burnup, at: i64) -> String {
    match b.unit {
        Unit::Percent if !within_a_day(b) => {
            format!("{} {}", short(b, at), &b.zone.iso(at)[11..16])
        }
        _ => short(b, at),
    }
}

/// The crossings of the limit's cutoffs, each in the color of its severity,
/// with the time of day when that fits `width`.
fn crossing_line(b: &Burnup, pal: &Palette, width: usize) -> Line<'static> {
    const GAP: &str = "  ";
    if b.crossings.is_empty() {
        return Line::styled("no limit known", style(pal, pal.inactive));
    }
    let build = |at: &dyn Fn(i64) -> String| {
        let mut spans = Vec::new();
        for c in &b.crossings {
            let text = match c.state {
                CrossState::Crossed { at: t } => format!("{}% {}", c.pct, at(t)),
                CrossState::Projected { at: t } => format!("{}% about {}", c.pct, at(t)),
                CrossState::Beyond { .. } => format!("{}% not reached", c.pct),
                CrossState::Unknown => format!("{}% too early", c.pct),
            };
            let ink = match c.state {
                CrossState::Crossed { .. } | CrossState::Projected { .. } if c.pct >= PERCENT => {
                    pal.error
                }
                CrossState::Crossed { .. } | CrossState::Projected { .. } if c.pct >= NEAR => {
                    pal.warn
                }
                _ => pal.inactive,
            };
            if !spans.is_empty() {
                spans.push(Span::raw(GAP));
            }
            spans.push(Span::styled(text, style(pal, ink)));
        }
        Line::from(spans)
    };
    let long = build(&|at| moment(b, at));
    if long.width() <= width {
        long
    } else {
        build(&|at| short(b, at))
    }
}

/// What each glyph draws.
fn legend(b: &Burnup, dots: bool) -> String {
    let used = match b.unit {
        Unit::Dollars => "spent",
        Unit::Percent => "used",
    };
    let mut parts = vec![
        format!("{} {used}", if dots { DOT_ACTUAL } else { ACTUAL }),
        format!("{PROJECTION} projected"),
    ];
    if b.limit.is_some() {
        parts.push(format!(
            "{LIMIT_LINE} limit  {NEAR_LINE} 80%  {HALF_LINE} 50%"
        ));
        parts.push(format!("{MARKER} crossing"));
    }
    if b.billed.is_some() {
        parts.push(format!("{BILLED} reported by Claude"));
    }
    if !b.rate_limited.is_empty() {
        parts.push(format!("{RATE_LIMITED} rate limited"));
    }
    parts.join("  ")
}

fn style(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

/// The plot as spans of whole-cell glyphs, top row first.
fn solid_rows(b: &Burnup, pal: &Palette, plot: &Plot) -> Vec<Vec<Span<'static>>> {
    cells(b, plot)
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|r| {
                    let ink = match r {
                        Role::MarkerOnFill => on_fill(pal, Role::Actual.ink(pal)),
                        _ => style(pal, r.ink(pal)),
                    };
                    Span::styled(r.glyph().to_string(), ink)
                })
                .collect()
        })
        .collect()
}

/// What a dot draws. A cell shows the fill, else the projection, else the
/// reference lines. The order of the variants only picks the role among dots
/// of one of those layers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Dot {
    /// The used area at this whole percent of the limit.
    Used(u8),
    Half,
    Near,
    Projection,
    Limit,
}

impl Dot {
    pub(super) fn ink(self, pal: &Palette) -> Ink {
        match self {
            Dot::Used(pct) => pal.usage_ink(f64::from(pct)),
            Dot::Limit => pal.error,
            Dot::Half | Dot::Near => pal.track,
            Dot::Projection => pal.inactive,
        }
    }

    /// The style of a cell of the fill. A full cell gets a wash of its color,
    /// so the area reads as one shape on a light ground.
    pub(super) fn cell_style(self, ch: char, pal: &Palette) -> Style {
        let ink = self.ink(pal);
        let washed = matches!(self, Dot::Used(_)) && ch == DOT_ACTUAL;
        match pal.wash_of(ink).filter(|_| washed) {
            Some(ground) => style(pal, ink).bg(pal.color(ground)),
            None => style(pal, ink),
        }
    }

    /// The used area at `percent` of the limit, to the nearest whole percent.
    pub(super) fn used(percent: f64) -> Dot {
        Dot::Used(percent.clamp(0.0, 255.0).round() as u8)
    }
}

/// The last dot column of the used area, the last one at or before `now`.
fn last_filled(b: &Burnup, fine: &Plot) -> Option<usize> {
    (0..fine.width).rev().find(|x| fine.time(b, *x) <= b.now)
}

/// What the used area shows in dot column `x`. The last column shows the
/// value at `now`, so a day boundary between it and `now` does not leave the
/// fill a step short of the projection.
fn fill_value(b: &Burnup, fine: &Plot, x: usize) -> Option<f64> {
    let at = if last_filled(b, fine) == Some(x) {
        b.now
    } else {
        fine.time(b, x)
    };
    value_at(b, at).filter(|_| at <= b.now)
}

/// The dots of the projection, one connected path that starts in the dot
/// column right of the used area at the height of its top, and ends at the
/// period end. None when there is no projection. Each dot touches the next, so
/// a steep stretch has no gap.
fn projection_path(b: &Burnup, fine: &Plot) -> Vec<(usize, usize)> {
    let Some(end) = b.projected_end else {
        return Vec::new();
    };
    let Some(top) = last_filled(b, fine)
        .and_then(|x| fill_value(b, fine, x))
        .map(|v| fine.row(v))
    else {
        return Vec::new();
    };
    // The fill owns its last cell, so the projection starts in the next one.
    let start = last_filled(b, fine).map_or(0, |x| (x / DOT_COLS + 1) * DOT_COLS);
    if start >= fine.width {
        return Vec::new();
    }
    // The last dot column where the projection is still inside the plot.
    let last = (start..fine.width).rev().find(|x| {
        b.projected_at(fine.time(b, *x))
            .is_some_and(|v| v <= fine.top)
    });
    match last {
        Some(x) if x + 1 < fine.width => line_dots((start, top), (x, 0)),
        Some(x) => line_dots((start, top), (x, fine.row(end))),
        None => Vec::new(),
    }
}

/// Every second dot of `path`, so the projection reads as dotted.
fn dotted(path: &[(usize, usize)]) -> impl Iterator<Item = (usize, usize)> + '_ {
    path.iter().copied().step_by(PROJECTION_STEP)
}

/// Fills each dot column up to `now` solid from the bottom to its value, all
/// in the color of that value against the limit. The top dot of a column is
/// the value itself, so the edge of the fill is the used line.
fn fill_used(b: &Burnup, fine: &Plot, grid: &mut DotGrid<Dot>) {
    let last = fine.height - 1;
    for x in 0..fine.width {
        let Some(value) = fill_value(b, fine, x) else {
            continue;
        };
        let percent = b.limit.map_or(0.0, |l| value / l * PERCENT);
        for y in fine.row(value)..=last {
            grid.set(x, y, Dot::used(percent));
        }
    }
}

/// The plot as spans of Braille cells, top row first. The used area is a solid
/// fill, grown from the bottom of each dot column to its value. The dotted
/// projection takes the cells the fill leaves free, and the reference lines
/// the cells neither touches. A figure Claude reported and a rate limit stay
/// whole-cell glyphs over the dots; the line under the chart names the
/// crossings.
fn dot_rows(b: &Burnup, pal: &Palette, plot: &Plot) -> Vec<Vec<Span<'static>>> {
    let fine = Plot {
        width: plot.width * 2,
        height: plot.height * 4,
        top: plot.top,
    };
    let mut fill = DotGrid::new(plot.width, plot.height);
    fill_used(b, &fine, &mut fill);
    let mut projection = DotGrid::new(plot.width, plot.height);
    for (x, y) in dotted(&projection_path(b, &fine)) {
        projection.set(x, y, Dot::Projection);
    }
    let mut dots = DotGrid::new(plot.width, plot.height);
    let mut glyphs = vec![vec![Role::Empty; plot.width]; plot.height];
    for (y, row) in cells(b, &fine).into_iter().enumerate() {
        for (x, role) in row.into_iter().enumerate() {
            match role {
                Role::Near if x % NEAR_STEP == 0 => dots.set(x, y, Dot::Near),
                Role::Half if x % HALF_STEP == 0 => dots.set(x, y, Dot::Half),
                Role::Limit => dots.set(x, y, Dot::Limit),
                Role::Billed | Role::RateLimited => glyphs[y / 4][x / 2] = role,
                Role::Empty
                | Role::Actual
                | Role::Projection
                | Role::Near
                | Role::Half
                | Role::Marker
                | Role::MarkerOnFill => {}
            }
        }
    }
    (0..plot.height)
        .map(|row| {
            (0..plot.width)
                .map(|col| {
                    let drawn = fill
                        .cell(col, row)
                        .or_else(|| projection.cell(col, row))
                        .or_else(|| dots.cell(col, row));
                    match (glyphs[row][col], drawn) {
                        (Role::Empty, Some((ch, dot))) => {
                            Span::styled(ch.to_string(), dot.cell_style(ch, pal))
                        }
                        (Role::Empty, None) => Span::raw(" "),
                        (role, _) => {
                            Span::styled(role.glyph().to_string(), style(pal, role.ink(pal)))
                        }
                    }
                })
                .collect()
        })
        .collect()
}

/// Whether the plot may use Braille dots: the terminal shows symbols (the
/// icon is not off), the theme has color, and `AETOP_DOTS=0` was not set for
/// a font that draws Braille badly.
pub fn braille_ok(icon: Icon, mono: bool, dots_off: bool) -> bool {
    icon != Icon::Off && !mono && !dots_off
}

/// The label of each plot row: the limit in the alarm color, half of it and
/// zero, or the top of the scale when no limit is known. A row holds one label
/// and the limit wins it.
fn axis_labels(b: &Burnup, plot: &Plot, pal: &Palette) -> Vec<Option<(String, Ink)>> {
    let mut labels = vec![None; plot.height];
    let mut put = |value: f64, ink: Ink| {
        let row: &mut Option<(String, Ink)> = &mut labels[plot.row(value)];
        if row.is_none() {
            *row = Some((axis(b, value), ink));
        }
    };
    match b.limit {
        Some(limit) => {
            put(limit, pal.error);
            put(0.0, pal.inactive);
            put(limit * HALF_SHARE, pal.inactive);
        }
        None => {
            put(plot.top, pal.inactive);
            put(0.0, pal.inactive);
        }
    }
    labels
}

fn indented(mut line: Line<'static>, pad: usize) -> Line<'static> {
    line.spans.insert(0, Span::raw(" ".repeat(pad)));
    line
}

/// The chart lines for a plot area `width` columns wide and `rows` tall: the
/// plot, the date axis, and as many lines under it as leave the plot readable.
fn chart_lines(
    known: Option<&Burnup>,
    pal: &Palette,
    width: usize,
    rows: usize,
    dots: bool,
) -> Vec<Line<'static>> {
    let empty = empty_chart();
    let b = known.unwrap_or(&empty);
    let gutter = if width >= GUTTER + MIN_PLOT_COLS {
        GUTTER
    } else {
        0
    };
    let axis_rows = AXIS_ROWS.min(rows.saturating_sub(MIN_PLOT_ROWS));
    let mut plot_height = rows - axis_rows;
    let mut under = Vec::new();
    // The lines under the plot start in the column the labels do.
    let pad = usize::from(gutter > 0);
    let room = width - pad;
    let quiet = |text: String| Line::styled(fit(&text, room), style(pal, pal.inactive));
    // The dots need no legend: the title says what is charted and the line of
    // crossings names the cutoffs.
    let legend =
        (!dots || b.billed.is_some() || !b.rate_limited.is_empty()).then(|| quiet(legend(b, dots)));
    for (line, plot_rows) in [
        (known.map(|b| crossing_line(b, pal, room)), MIN_PLOT_ROWS),
        (legend, LEGEND_PLOT_ROWS),
        (b.rate_limited_line().map(quiet), RATE_PLOT_ROWS),
    ] {
        let Some(line) = line.filter(|_| plot_height > plot_rows) else {
            continue;
        };
        plot_height -= 1;
        under.push(indented(line, pad));
    }
    let plot = Plot::new(b, width - gutter, plot_height);
    let plot_rows = if dots {
        dot_rows(b, pal, &plot)
    } else {
        solid_rows(b, pal, &plot)
    };
    let labels = axis_labels(b, &plot, pal);
    let mut out = Vec::new();
    for (row, label) in plot_rows.into_iter().zip(labels) {
        let mut spans = Vec::new();
        if gutter > 0 {
            let (text, ink) = label.unwrap_or((String::new(), pal.inactive));
            spans.push(Span::styled(
                format!("{text:>w$} ", w = gutter - 1),
                style(pal, ink),
            ));
        }
        spans.extend(row);
        out.push(Line::from(spans));
    }
    if axis_rows == 0 {
        return out;
    }
    let (first, last) = known.map_or_else(Default::default, |b| {
        (axis_date(b, b.start), axis_date(b, b.end - 1))
    });
    let gap = plot.width.saturating_sub(first.len() + last.len());
    out.push(Line::styled(
        format!("{:>w$}{first}{}{last}", "", " ".repeat(gap), w = gutter),
        style(pal, pal.inactive),
    ));
    out.extend(under);
    out
}

/// Draws the panel for one burn-up.
pub(super) fn render_burnup(
    screen: &mut Frame,
    area: Rect,
    b: Option<&Burnup>,
    pal: &Palette,
    dots: bool,
) {
    if area.height == 0 {
        return;
    }
    let note = b.map_or_else(|| "no limit known".to_string(), subject);
    let block = Panel::new("Burn-up")
        .note(widgets::dim(pal, note))
        .block(pal, area)
        .padding(Padding::ZERO);
    let inner = block.inner(area);
    let (width, rows) = (
        usize::from(inner.width.saturating_sub(Panel::padding(area).right)),
        usize::from(inner.height),
    );
    let lines = if width == 0 || rows == 0 {
        Vec::new()
    } else {
        chart_lines(b, pal, width, rows, dots)
    };
    screen.render_widget(Paragraph::new(lines).block(block), area);
}

pub fn render(frame: &mut Frame, area: Rect, data: &Data, pal: &Palette, dots: bool) {
    render_burnup(frame, area, data.limits.charted(), pal, dots);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::a11y::{contrast, rgb_of, NON_TEXT_CONTRAST};
    use crate::tui::theme::{ColorDepth, Theme};

    #[test]
    fn the_used_area_takes_its_ink_from_the_usage_gradient() {
        let pal = Theme::Standard.palette(ColorDepth::True);
        assert_eq!(Dot::used(0.0).ink(&pal), pal.usage_ink(0.0));
        assert_eq!(Dot::used(69.6).ink(&pal), pal.usage_ink(70.0));
        assert_eq!(Dot::used(400.0).ink(&pal), pal.usage_ink(255.0));
    }

    #[test]
    fn a_full_cell_of_the_fill_has_a_wash_in_the_light_theme_only() {
        let ground =
            |theme: Theme, dot: Dot, ch| dot.cell_style(ch, &theme.palette(ColorDepth::True)).bg;
        let used = Dot::used(10.0);

        assert!(ground(Theme::Light, used, DOT_ACTUAL).is_some());
        assert_eq!(ground(Theme::Light, used, '\u{28c0}'), None);
        assert_eq!(ground(Theme::Light, Dot::Limit, DOT_ACTUAL), None);
        assert_eq!(ground(Theme::Standard, used, DOT_ACTUAL), None);
    }

    #[test]
    fn the_used_area_stays_readable_on_a_dark_ground() {
        let pal = Theme::Standard.palette(ColorDepth::True);
        let bg = rgb_of(pal.bg);
        for pct in [0.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0] {
            let ratio = contrast(rgb_of(Dot::used(pct).ink(&pal)), bg);
            assert!(ratio >= NON_TEXT_CONTRAST, "{pct}% is {ratio:.2}");
        }
    }

    fn line(points: Vec<(i64, f64)>, now: i64) -> Burnup {
        Burnup {
            unit: Unit::Percent,
            period: LimitPeriod::FiveHour,
            start: 0,
            end: 1_000,
            now,
            zone: crate::tz::Zone::Utc,
            basis: Basis::Line,
            points,
            actual: Vec::new(),
            total: 0.0,
            projected_end: None,
            limit: Some(100.0),
            billed: None,
            crossings: Vec::new(),
            rate_limited: Vec::new(),
        }
    }

    #[test]
    fn the_curve_passes_through_each_reading_and_never_goes_down() {
        // Arrange
        let points = vec![(0, 0.0), (100, 10.0), (200, 10.0), (300, 60.0), (400, 62.0)];
        let burnup = line(points.clone(), 400);

        // Act
        let values: Vec<f64> = (0..=400).map(|at| value_at(&burnup, at).unwrap()).collect();

        // Assert
        for (at, expected) in &points {
            assert!((values[*at as usize] - expected).abs() < 1e-9);
        }
        assert!(values.windows(2).all(|pair| pair[1] >= pair[0] - 1e-9));
        assert!(values.iter().all(|v| (0.0..=62.0 + 1e-9).contains(v)));
    }

    fn fine(b: &Burnup) -> Plot {
        let p = Plot::new(b, 10, 5);
        Plot {
            width: p.width * 2,
            height: p.height * 4,
            top: p.top,
        }
    }

    /// Whether dot `(x, y)` is set in `grid`.
    fn lit(grid: &DotGrid<Dot>, x: usize, y: usize) -> bool {
        let Some((ch, _)) = grid.cell(x / 2, y / 4) else {
            return false;
        };
        let mut probe = DotGrid::new(1, 1);
        probe.set(x % 2, y % 4, 0u8);
        let bit = probe.cell(0, 0).map_or(0, |(c, _)| c as u32 - 0x2800);
        (ch as u32 - 0x2800) & bit != 0
    }

    fn filled(b: &Burnup) -> (DotGrid<Dot>, Plot) {
        let f = fine(b);
        let mut grid = DotGrid::new(f.width / 2, f.height / 4);
        fill_used(b, &f, &mut grid);
        (grid, f)
    }

    /// A monthly dollar limit with a steady daily spend, so the used area
    /// climbs through the 50 and 80 percent lines.
    fn climbing_month() -> Burnup {
        use crate::limits::{Limit, Origin};
        const DAY: i64 = 86_400;
        const DAYS: i64 = 20;
        const DAILY_USD: f64 = 26.0;
        const LIMIT_USD: f64 = 600.0;
        const PERIOD_DAYS: i64 = 30;
        let events: Vec<crate::UsageEvent> = (0..DAYS)
            .map(|d| crate::UsageEvent {
                timestamp: d * DAY + 1,
                cost_usd: DAILY_USD,
                ..crate::UsageEvent::default()
            })
            .collect();
        let limit = Limit {
            unit: Unit::Dollars,
            period: LimitPeriod::Monthly,
            origin: Origin::Manual,
            used: DAILY_USD * DAYS as f64,
            limit: LIMIT_USD,
            start: 0,
            end: PERIOD_DAYS * DAY,
        };
        let inputs = crate::burnup::Inputs {
            events: &events,
            readings: &[],
            billed: None,
            now: DAYS * DAY,
        };
        crate::burnup::burnup(&limit, crate::tz::Zone::Utc, inputs).unwrap()
    }

    #[test]
    fn a_cutoff_line_does_not_erase_the_used_area_under_it() {
        // Arrange
        let b = climbing_month();
        let plot = Plot::new(&b, 40, 6);

        // Act
        let grid = cells(&b, &plot);

        // Assert
        let last_used = (0..plot.width)
            .rev()
            .find(|col| grid.iter().any(|row| row[*col] == Role::Actual))
            .unwrap();
        let top = plot.row(b.total);
        for (row, cells) in grid.iter().enumerate().skip(top) {
            assert!(cells[last_used] == Role::Actual, "row {row}");
        }
    }

    #[test]
    fn a_column_is_filled_from_the_bottom_to_its_value_with_no_dot_missing() {
        // Arrange
        let b = line(vec![(0, 10.0), (400, 60.0)], 400);

        // Act
        let (grid, f) = filled(&b);

        // Assert
        for x in 0..f.width {
            let at = f.time(&b, x);
            if at > b.now {
                continue;
            }
            let top = f.row(fill_value(&b, &f, x).unwrap());
            for y in 0..f.height {
                assert_eq!(lit(&grid, x, y), y >= top, "dot ({x}, {y})");
            }
        }
    }

    #[test]
    fn the_fill_top_is_the_value_so_a_steep_rise_has_no_gap_under_it() {
        // Arrange
        let b = line(vec![(0, 0.0), (100, 5.0), (200, 90.0)], 300);

        // Act
        let (grid, f) = filled(&b);

        // Assert
        for x in 0..f.width {
            let at = f.time(&b, x);
            if at <= b.now {
                let top = f.row(value_at(&b, at).unwrap());
                assert!(lit(&grid, x, top), "column {x} lacks its top dot");
                assert!(top == 0 || !lit(&grid, x, top - 1), "column {x} overshoots");
            }
        }
    }

    #[test]
    fn the_fill_draws_nothing_after_now() {
        let b = line(vec![(0, 0.0), (400, 40.0)], 400);
        let (grid, f) = filled(&b);
        assert!((0..f.height).any(|y| lit(&grid, 0, y)));
        assert!((0..f.height).all(|y| !lit(&grid, f.width - 1, y)));
    }

    #[test]
    fn a_reference_line_never_removes_a_fill_dot() {
        // Arrange
        let pal = Theme::Standard.palette(ColorDepth::True);
        let b = line(vec![(0, 10.0), (500, 90.0)], 500);
        let plot = Plot::new(&b, 10, 12);
        let (grid, _) = {
            let f = Plot {
                width: plot.width * 2,
                height: plot.height * 4,
                top: plot.top,
            };
            let mut grid = DotGrid::new(plot.width, plot.height);
            fill_used(&b, &f, &mut grid);
            (grid, f)
        };

        // Act
        let rows = dot_rows(&b, &pal, &plot);

        // Assert
        for (row, spans) in rows.iter().enumerate() {
            for (col, span) in spans.iter().enumerate() {
                if let Some((ch, _)) = grid.cell(col, row) {
                    assert_eq!(span.content, ch.to_string(), "cell ({col}, {row})");
                }
            }
        }
    }

    fn projecting(total: f64, end: f64) -> Burnup {
        let mut b = line(vec![(0, 0.0), (400, total)], 400);
        b.total = total;
        b.projected_end = Some(end);
        b
    }

    #[test]
    fn the_projection_is_one_connected_path_to_the_end_or_through_the_top() {
        for end in [45.0, 100.0, 400.0] {
            // Arrange
            let b = projecting(40.0, end);
            let f = fine(&b);

            // Act
            let path = projection_path(&b, &f);

            // Assert
            assert_eq!(path.first().map(|d| d.1), Some(f.row(40.0)), "end {end}");
            let (x, y) = *path.last().unwrap();
            if end <= f.top {
                assert_eq!((x, y), (f.width - 1, f.row(end)), "end {end}");
            } else {
                // A steep pace leaves the plot before the period ends.
                assert!(x < f.width - 1 && y == 0, "end {end}: {x}, {y}");
            }
            assert!(
                path.windows(2)
                    .all(|w| w[0].0.abs_diff(w[1].0) <= 1 && w[0].1.abs_diff(w[1].1) <= 1),
                "gap in {path:?}"
            );
        }
    }

    #[test]
    fn the_projection_starts_right_of_the_fill_at_its_top_even_across_a_day_boundary() {
        // Arrange: a daily series whose last day starts between the last
        // filled dot column and now.
        let mut b = line(Vec::new(), 0);
        b.basis = Basis::Daily;
        b.unit = Unit::Dollars;
        b.start = 0;
        b.end = 10 * 86_400;
        b.now = 3 * 86_400 + 600;
        b.actual = vec![5.0, 10.0, 20.0, 60.0];
        b.total = 60.0;
        b.limit = Some(100.0);
        b.projected_end = Some(90.0);
        let f = Plot {
            width: 200,
            height: 20,
            top: 100.0,
        };
        let (grid, f) = (
            {
                let mut g = DotGrid::new(f.width / 2, f.height / 4);
                fill_used(&b, &f, &mut g);
                g
            },
            f,
        );

        // Act
        let path = projection_path(&b, &f);

        // Assert
        let last = (0..f.width)
            .rev()
            .find(|x| lit(&grid, *x, f.height - 1))
            .unwrap();
        let top = (0..f.height).find(|y| lit(&grid, last, *y)).unwrap();
        assert_eq!(path.first(), Some(&((last / DOT_COLS + 1) * DOT_COLS, top)));
        assert!((0..f.height).all(|y| !lit(&grid, path[0].0, y)));
    }

    #[test]
    fn a_projection_dot_shows_in_the_cell_after_the_fill_for_an_even_and_an_odd_last_column() {
        let pal = Theme::Standard.palette(ColorDepth::True);
        for now in [500, 540] {
            // Arrange
            let mut b = projecting(40.0, 100.0);
            b.now = now;
            let plot = Plot::new(&b, 10, 8);
            let f = Plot {
                width: plot.width * 2,
                height: plot.height * 4,
                top: plot.top,
            };
            let last = last_filled(&b, &f).unwrap();

            // Act
            let rows = dot_rows(&b, &pal, &plot);

            // Assert
            let (x, y) = projection_path(&b, &f)[0];
            let span = &rows[y / 4][x / 2];
            assert_eq!(x / 2, last / 2 + 1, "now {now}, last column {last}");
            assert_eq!(
                span.style.fg,
                Some(pal.color(Dot::Projection.ink(&pal))),
                "now {now}, last column {last}: {:?}",
                span.content
            );
            assert!(span
                .content
                .chars()
                .all(|c| ('\u{2800}'..='\u{28ff}').contains(&c)));
        }
    }

    #[test]
    fn the_projection_is_dotted_and_there_is_none_without_a_projected_end() {
        let b = projecting(40.0, 100.0);
        let path = projection_path(&b, &fine(&b));
        assert_eq!(dotted(&path).count(), path.len().div_ceil(PROJECTION_STEP));
        let mut none = projecting(40.0, 100.0);
        none.projected_end = None;
        assert!(projection_path(&none, &fine(&none)).is_empty());
    }

    #[test]
    fn no_reference_dot_shares_a_cell_with_a_projection_dot() {
        // Arrange
        let pal = Theme::Standard.palette(ColorDepth::True);
        let b = projecting(47.0, 170.0);
        let plot = Plot::new(&b, 40, 14);
        let f = Plot {
            width: plot.width * 2,
            height: plot.height * 4,
            top: plot.top,
        };
        let mut fill = DotGrid::new(plot.width, plot.height);
        fill_used(&b, &f, &mut fill);
        let projected: std::collections::HashSet<(usize, usize)> = dotted(&projection_path(&b, &f))
            .map(|(x, y)| (x / 2, y / 4))
            .filter(|(col, row)| fill.cell(*col, *row).is_none())
            .collect();
        assert!(projected.len() > 10);

        // Act
        let rows = dot_rows(&b, &pal, &plot);

        // Assert
        let reference = [pal.error, pal.track].map(|ink| pal.color(ink));
        for (row, spans) in rows.iter().enumerate() {
            for (col, span) in spans.iter().enumerate() {
                // A whole-cell marker replaces the dots under it.
                let dotted_cell = span
                    .content
                    .chars()
                    .all(|c| ('\u{2800}'..='\u{28ff}').contains(&c));
                if dotted_cell && projected.contains(&(col, row)) {
                    assert_eq!(
                        span.style.fg,
                        Some(pal.color(Dot::Projection.ink(&pal))),
                        "cell ({col}, {row}) {:?}",
                        span.content
                    );
                    assert!(!reference.contains(&span.style.fg.unwrap()));
                }
            }
        }
    }
}
