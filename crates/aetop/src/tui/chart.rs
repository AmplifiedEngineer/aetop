// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! A bar chart with axes, for a spend or token series. aekit lays out and
//! draws the bars, the y axis and the rows under them; this module words
//! them: dates, weekdays, the totals line and the readout of a bar. `Plot`
//! is the layout and the data, so the cursor lands on the bar it points at.

use super::data::{DayPoint, Slots};
use super::fmt::{axis_money_for_step, axis_tokens, compact, fit, money, WEEKDAYS};
use super::theme::{Ink, Palette, PaletteExt, SERIES};
use crate::aggregate::date_key;
use crate::query::weekday;
use aekit::tui::charts::{BarChart, BarLayout, BarPoint, XLabel};
use aekit::tui::ratatui::buffer::Buffer;
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::style::Style;
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Widget;
use std::collections::BTreeMap;

pub use aekit::tui::charts::PATTERNS;

/// The most letters of a weekday a cell shows.
const MAX_WEEKDAY_LETTERS: u16 = 3;

/// What a chart plots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Cost,
    Tokens,
}

impl Metric {
    /// A value as it reads in text: `$1.25` or `23.8K`.
    pub fn show(self, v: f64) -> String {
        match self {
            Metric::Cost => money(v),
            Metric::Tokens => compact(v.round() as u64),
        }
    }

    /// A label for a grid line of an axis whose lines are `step` apart.
    fn axis_label(self, v: f64, step: f64) -> String {
        match self {
            Metric::Cost => axis_money_for_step(v, step),
            Metric::Tokens => axis_tokens(v),
        }
    }
}

/// One bar: a day, or several days added up when the range is wider than the
/// plot.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub first: i64,
    pub last: i64,
    pub cost: f64,
    pub tokens: u64,
    pub messages: usize,
    /// Cost per model, by model name.
    pub models: Vec<(String, f64)>,
}

impl Bar {
    pub fn value(&self, metric: Metric) -> f64 {
        match metric {
            Metric::Cost => self.cost,
            Metric::Tokens => self.tokens as f64,
        }
    }

    pub fn days(&self) -> i64 {
        self.last - self.first + 1
    }

    pub fn contains(&self, day: i64) -> bool {
        (self.first..=self.last).contains(&day)
    }

    /// The model that cost the most, with its share of the bar's cost.
    pub fn top_model(&self) -> Option<(&str, f64)> {
        let (name, cost) = self
            .models
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))?;
        (self.cost > 0.0).then(|| (name.as_str(), cost / self.cost))
    }
}

/// The days of `series` in groups of `per`, each added up into a bar.
pub fn bars(series: &[DayPoint], per: usize) -> Vec<Bar> {
    series
        .chunks(per.max(1))
        .map(|days| {
            let mut models: BTreeMap<&str, f64> = BTreeMap::new();
            for d in days {
                for (name, cost) in &d.models {
                    *models.entry(name.as_str()).or_default() += cost;
                }
            }
            Bar {
                first: days[0].day,
                last: days[days.len() - 1].day,
                cost: days.iter().map(|d| d.cost_usd).sum(),
                tokens: days.iter().map(|d| d.tokens).sum(),
                messages: days.iter().map(|d| d.messages).sum(),
                models: models
                    .into_iter()
                    .map(|(name, cost)| (name.to_string(), cost))
                    .collect(),
            }
        })
        .collect()
}

/// A series laid out in a panel: the layout and the bars it adds up.
#[derive(Debug, Clone)]
pub struct Plot {
    panel: Rect,
    pub layout: BarLayout,
    pub bars: Vec<Bar>,
    pub metric: Metric,
    pub scale: Scale,
}

/// What one point of a series is: a day, or an hour whose `day` holds the
/// second it starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Days,
    Hours,
}

impl Plot {
    pub fn new(panel: Rect, series: &[DayPoint], metric: Metric) -> Plot {
        Plot::laid_out(panel, series, metric, Scale::Days)
    }

    /// The cost per hour of a series of hours.
    pub fn hourly(panel: Rect, series: &[DayPoint]) -> Plot {
        Plot::laid_out(panel, series, Metric::Cost, Scale::Hours)
    }

    fn laid_out(panel: Rect, series: &[DayPoint], metric: Metric, scale: Scale) -> Plot {
        let points = points(series, metric, None);
        let layout = chart(&points, series, metric, scale, Foot::default()).layout(panel);
        Plot {
            panel,
            bars: bars(series, layout.per()),
            layout,
            metric,
            scale,
        }
    }

    /// The index of the bar holding `day`.
    pub fn index_of(&self, day: i64) -> Option<usize> {
        self.bars.iter().position(|b| b.contains(day))
    }

    /// The bar the readout shows before the cursor is moved: the one holding
    /// today, else the newest.
    pub fn default_index(&self, today: i64) -> Option<usize> {
        self.index_of(today)
            .or_else(|| self.bars.len().checked_sub(1))
    }

    /// The index of the tallest bar, if any bar has a value.
    pub fn peak_index(&self) -> Option<usize> {
        self.layout.peak_index()
    }
}

/// What the chart shows besides the bars.
#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    /// Stack each bar by model, in the colors of these slots, instead of
    /// drawing it in the accent.
    pub stack: Option<&'a Slots>,
    /// The bar the cursor is on, if it was moved or hovered.
    pub cursor: Option<usize>,
    /// The day number of today, to mark its bar.
    pub today: i64,
}

/// The points of `series` for the chart: the metric as the value, and with
/// `slots` a layer per model, biggest first.
fn points(series: &[DayPoint], metric: Metric, slots: Option<&Slots>) -> Vec<BarPoint> {
    series
        .iter()
        .map(|d| {
            let value = match metric {
                Metric::Cost => d.cost_usd,
                Metric::Tokens => d.tokens as f64,
            };
            let point = BarPoint::new(value);
            let Some(slots) = slots else { return point };
            slots
                .order
                .iter()
                .enumerate()
                .fold(point, |point, (rank, name)| {
                    let cost = d
                        .models
                        .iter()
                        .find(|(m, _)| m == name)
                        .map_or(0.0, |(_, c)| *c);
                    point.stack(rank, slots.slot(name), cost)
                })
        })
        .collect()
}

/// The label under a bar that starts at point `point`: its day of the month,
/// or its hour of the clock.
fn tick_label(series: &[DayPoint], scale: Scale, point: usize) -> String {
    let first = series[point].day;
    match scale {
        Scale::Days => day_number(first),
        Scale::Hours => match hour_number(first).as_str() {
            "" => "0".to_string(),
            h => h.to_string(),
        },
    }
}

/// The labels under the bars: a number under each bar when a bar is one
/// point, else the first, middle and last date of a chart of days.
fn x_labels(layout: &BarLayout, series: &[DayPoint], scale: Scale) -> Vec<XLabel> {
    if layout.per() == 1 {
        layout.tick_labels(|bar| tick_label(series, scale, bar))
    } else if scale == Scale::Days {
        layout.spread_labels(|i| date_key(series[i].day), |i| short_date(series[i].day))
    } else {
        Vec::new()
    }
}

/// The weekday of a day in a cell of `cell` columns: three letters, two or
/// one, so the labels of one chart all look alike.
fn weekday_label(day: i64, cell: u16) -> String {
    let letters = usize::from(cell.saturating_sub(1).clamp(1, MAX_WEEKDAY_LETTERS));
    WEEKDAYS[weekday(day)][..letters].to_string()
}

/// The line under the bars: the total at the left, what is said about it at
/// the right.
fn foot_line(line: &str, width: u16, style: Style) -> Line<'static> {
    let (total, rest) = line.split_once(STATS_GAP).unwrap_or((line, ""));
    let room = usize::from(width);
    let rest_width = rest.chars().count().min(room);
    let pad = room.saturating_sub(total.chars().count() + rest_width);
    Line::from(vec![
        Span::styled(total.to_string(), style),
        Span::raw(" ".repeat(pad)),
        Span::styled(rest.to_string(), style),
    ])
}

/// How the line under the bars is drawn. Its row is always asked for, so the
/// layout does not depend on it.
#[derive(Debug, Clone, Copy, Default)]
struct Foot {
    /// Leave the line to the caller, as a stacked chart does for its legend.
    stacked: bool,
    style: Style,
    today: i64,
}

/// The chart of `points`, worded for `series`.
fn chart<'a>(
    points: &'a [BarPoint],
    series: &'a [DayPoint],
    metric: Metric,
    scale: Scale,
    foot: Foot,
) -> BarChart<'a> {
    let chart = BarChart::new(points)
        .axis_label(move |value, step| metric.axis_label(value, step))
        .x_labels(move |layout| x_labels(layout, series, scale))
        .footer(move |_, width| {
            if foot.stacked {
                return Line::default();
            }
            let room = usize::from(width);
            let line = match scale {
                Scale::Days => stats(metric, series, foot.today, room),
                Scale::Hours => hour_stats(series, room),
            };
            foot_line(&line, width, foot.style)
        });
    match scale {
        Scale::Days => {
            chart.sub_label(move |first, _, cell| weekday_label(series[first].day, cell))
        }
        Scale::Hours => chart,
    }
}

/// Draws the chart inside the panel `plot` was laid out in. The caller draws
/// the box, and the legend on `plot.layout.footer_area()` when the bars are
/// stacked.
pub fn render(buf: &mut Buffer, plot: &Plot, series: &[DayPoint], view: &View, pal: &Palette) {
    let slots = view.stack.filter(|_| plot.metric == Metric::Cost);
    let points = points(series, plot.metric, slots);
    let foot = Foot {
        stacked: view.stack.is_some(),
        style: Style::default().fg(pal.color(pal.inactive)),
        today: view.today,
    };
    let today = series.iter().position(|d| d.day == view.today);
    let chart = chart(&points, series, plot.metric, plot.scale, foot)
        .palette(*pal)
        .stacked(slots.is_some())
        .cursor(view.cursor)
        .today(today);
    (&chart).render(plot.panel, buf);
}

/// `Thu 2026-09-03`.
pub fn day_label(day: i64) -> String {
    format!("{} {}", WEEKDAYS[weekday(day)], date_key(day))
}

/// `09-03`, the date without its year.
fn short_date(day: i64) -> String {
    date_key(day)[5..].to_string()
}

/// The readout of bar `i`, for the cursor.
pub fn readout_at(plot: &Plot, i: usize, today: i64, width: usize) -> String {
    let Some(bar) = plot.bars.get(i) else {
        return String::new();
    };
    let peak = plot.peak_index() == Some(i);
    readout(plot, bar, bar.contains(today), peak, width)
}

/// The readout line for a bar: its date and tags, then its numbers, each part
/// added only while it fits.
pub fn readout(plot: &Plot, bar: &Bar, today: bool, peak: bool, width: usize) -> String {
    let mut head = if bar.days() == 1 {
        day_label(bar.first)
    } else {
        format!(
            "{} to {} ({} days)",
            short_date(bar.first),
            short_date(bar.last),
            bar.days()
        )
    };
    if today {
        head.push_str(" today");
    }
    if peak {
        head.push_str(" peak");
    }
    let cost = money(bar.cost);
    let tokens = format!("{} tok", compact(bar.tokens));
    let msgs = format!("{} msgs", bar.messages);
    let mut parts = vec![head];
    match plot.metric {
        Metric::Cost => parts.extend([cost, msgs, tokens]),
        Metric::Tokens => parts.extend([tokens, cost, msgs]),
    }
    if let (Metric::Cost, Some((model, share))) = (plot.metric, bar.top_model()) {
        let name = model.strip_prefix("claude-").unwrap_or(model);
        parts.push(format!("{name} {:.0}%", share * 100.0));
    }
    let mut out = String::new();
    for part in parts {
        let next = if out.is_empty() {
            part
        } else {
            format!("{out}  {part}")
        };
        if next.chars().count() > width {
            if out.is_empty() {
                return fit(&next, width);
            }
            break;
        }
        out = next;
    }
    out
}

/// What parts the total from the figures about it in a line of totals.
const STATS_GAP: &str = "  ";

/// The totals line, the longest form that fits.
pub fn stats(m: Metric, series: &[DayPoint], today: i64, width: usize) -> String {
    let value = |d: &DayPoint| match m {
        Metric::Cost => d.cost_usd,
        Metric::Tokens => d.tokens as f64,
    };
    let total: f64 = series.iter().map(value).sum();
    let peak = series.iter().map(value).fold(0.0, f64::max);
    let peak_day = series.iter().find(|d| value(d) == peak && peak > 0.0);
    // The average is per day that has happened, so a week still in progress
    // is not pulled down by the days to come.
    let elapsed = series.iter().filter(|d| d.day <= today).count();
    let avg = if elapsed == 0 {
        0.0
    } else {
        total / elapsed as f64
    };
    let on = peak_day.map_or(String::new(), |d| format!(" on {}", short_date(d.day)));
    let forms = [
        format!(
            "total {}  peak {}{on}  avg {}/day",
            m.show(total),
            m.show(peak),
            m.show(avg)
        ),
        format!(
            "total {}  peak {}  avg {}/day",
            m.show(total),
            m.show(peak),
            m.show(avg)
        ),
        format!(
            "total {}  peak {}  avg {}",
            m.show(total),
            m.show(peak),
            m.show(avg)
        ),
        format!("total {}  peak {}", m.show(total), m.show(peak)),
        format!("total {}", m.show(total)),
    ];
    for form in &forms {
        if form.chars().count() <= width {
            return form.clone();
        }
    }
    fit(&forms[4], width)
}

/// The day of the month, `1` to `31`.
fn day_number(day: i64) -> String {
    date_key(day)[8..].trim_start_matches('0').to_string()
}

/// The hour of the clock a second falls in, `0` to `23`.
fn hour_number(at: i64) -> String {
    crate::tz::clock(at)[..2]
        .trim_start_matches('0')
        .to_string()
}

/// `14:00`, the whole hour a second starts.
fn hour_label(at: i64) -> String {
    format!("{}:00", &crate::tz::clock(at)[..2])
}

/// The totals line of an hour chart, the longest form that fits.
fn hour_stats(series: &[DayPoint], width: usize) -> String {
    let total: f64 = series.iter().map(|d| d.cost_usd).sum();
    let peak = series.iter().map(|d| d.cost_usd).fold(0.0, f64::max);
    let at = series
        .iter()
        .find(|d| d.cost_usd == peak && peak > 0.0)
        .map_or(String::new(), |d| format!(" at {}", hour_label(d.day)));
    let forms = [
        format!("total {}  peak {}{at}", money(total), money(peak)),
        format!("total {}  peak {}", money(total), money(peak)),
        format!("total {}", money(total)),
    ];
    for form in &forms {
        if form.chars().count() <= width {
            return form.clone();
        }
    }
    fit(&forms[2], width)
}

/// The ink of a model's series color, for the legend and the Models table.
pub fn series_ink(pal: &Palette, slot: usize) -> Ink {
    pal.series[slot % SERIES]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::{ColorDepth, Theme};
    use aekit::tui::charts::{HALF_ROW, ROW_EIGHTHS};
    use aekit::tui::ratatui::style::Modifier;

    /// Vertical eighth blocks, one to eight eighths of a cell.
    const EIGHTHS: [char; 8] = [
        '\u{2581}', '\u{2582}', '\u{2583}', '\u{2584}', '\u{2585}', '\u{2586}', '\u{2587}',
        '\u{2588}',
    ];

    fn pal() -> Palette {
        Theme::Standard.palette(ColorDepth::True)
    }

    /// 2026-08-05, a Wednesday.
    const FIRST: i64 = 20_670;

    fn series(costs: &[f64]) -> Vec<DayPoint> {
        costs
            .iter()
            .enumerate()
            .map(|(i, c)| DayPoint {
                day: FIRST + i as i64,
                cost_usd: *c,
                tokens: (*c * 1000.0) as u64,
                messages: usize::from(*c > 0.0),
                models: if *c > 0.0 {
                    vec![("claude-opus-5".to_string(), *c)]
                } else {
                    Vec::new()
                },
            })
            .collect()
    }

    fn draw(panel: Rect, series: &[DayPoint], cursor: Option<usize>) -> (Plot, Buffer) {
        draw_with(panel, series, cursor, None, &pal())
    }

    fn draw_with(
        panel: Rect,
        series: &[DayPoint],
        cursor: Option<usize>,
        stack: Option<&Slots>,
        pal: &Palette,
    ) -> (Plot, Buffer) {
        let plot = Plot::new(panel, series, Metric::Cost);
        let mut buf = Buffer::empty(panel);
        let view = View {
            stack,
            cursor,
            today: series.last().map_or(0, |d| d.day),
        };
        render(&mut buf, &plot, series, &view, pal);
        (plot, buf)
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (buf.area.x..buf.area.x + buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect()
    }

    fn screen(buf: &Buffer) -> String {
        (buf.area.y..buf.area.y + buf.area.height)
            .map(|y| row(buf, y))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn no_weekday_or_day_label_passes_the_right_edge_of_the_plot() {
        for panel_width in 30..=140 {
            for days in 1..=31 {
                let panel = Rect::new(0, 0, panel_width, 14);
                let (plot, buf) = draw(panel, &series(&vec![1.0; days]), None);
                let right = plot.layout.plot().right();
                for y in [plot.layout.sub_label_row(), plot.layout.x_label_row()]
                    .into_iter()
                    .flatten()
                {
                    for x in right..panel_width {
                        assert_eq!(
                            buf[(x, y)].symbol(),
                            " ",
                            "{panel_width} wide, {days} days, row {y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn small_dollar_peaks_get_distinct_axis_labels() {
        for peak in [0.0004, 0.002, 0.0035, 0.01, 0.37] {
            let plot = Plot::new(Rect::new(0, 0, 60, 18), &series(&[peak]), Metric::Cost);
            let labels: Vec<String> = plot
                .layout
                .axis()
                .ticks()
                .iter()
                .map(|t| plot.metric.axis_label(*t, plot.layout.axis().step))
                .collect();
            let mut unique = labels.clone();
            unique.dedup();
            assert_eq!(unique, labels, "peak {peak}");
            assert!(labels.len() >= 3, "peak {peak}: {labels:?}");
        }
    }

    #[test]
    fn a_bar_equal_to_an_axis_label_ends_on_that_labels_row() {
        for height in [1u16, 2, 3, 4, 5, 6, 7, 8, 9, 12] {
            let panel = Rect::new(0, 0, 40, height + 6);
            // Peak 400 gives the axis 0, 200, 400.
            for (value, label) in [(400.0, "$400"), (200.0, "$200")] {
                let series = series(&[value, 400.0]);
                let (plot, buf) = draw(panel, &series, None);
                let p = plot.layout.plot();
                if p.height < 6 && value < 400.0 {
                    continue; // a plot under six rows carries no middle line
                }
                let label_row = (p.y..p.y + p.height)
                    .find(|y| row(&buf, *y).contains(label))
                    .unwrap_or_else(|| panic!("no {label} at plot height {}", p.height));
                let x = plot.layout.bar_x(0);
                let top = (p.y..p.y + p.height)
                    .find(|y| buf[(x, *y)].symbol() != " " && buf[(x, *y)].symbol() != "\u{2504}")
                    .expect("a bar");
                assert_eq!(top, label_row, "{label} at plot height {}", p.height);
                if value == 400.0 {
                    // The top label sits in the middle of its row, so the
                    // bar that equals it ends in the middle of that row.
                    assert_eq!(
                        buf[(x, top)].symbol(),
                        EIGHTHS[HALF_ROW - 1].to_string(),
                        "plot height {}",
                        p.height
                    );
                }
            }
        }
    }

    #[test]
    fn buckets_add_up_days_cost_tokens_messages_and_models() {
        let mut s = series(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        s[1].models.push(("claude-haiku-5".to_string(), 0.5));
        let b = bars(&s, 2);
        assert_eq!(b.len(), 3);
        assert_eq!((b[0].first, b[0].last, b[0].cost), (FIRST, FIRST + 1, 3.0));
        assert_eq!(b[0].messages, 2);
        assert_eq!(b[0].tokens, 3_000);
        assert_eq!(b[0].models.len(), 2);
        assert_eq!(
            (b[2].first, b[2].last, b[2].days()),
            (FIRST + 4, FIRST + 4, 1)
        );
        assert_eq!(b[0].top_model().map(|(n, _)| n), Some("claude-opus-5"));
        let total: f64 = b.iter().map(|x| x.cost).sum();
        assert!((total - 15.0).abs() < 1e-9);
    }

    #[test]
    fn the_y_axis_labels_every_grid_line_with_round_values() {
        let s = series(&[1.0, 4.1, 0.5]);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 18), &s, None);
        let p = plot.layout.plot();
        assert_eq!(plot.layout.axis().max, 6.0);
        let label = |y: u16| {
            row(&buf, y)
                .chars()
                .skip(1)
                .take(usize::from(p.x - 2))
                .collect::<String>()
        };
        let ticks = plot.layout.axis().ticks();
        assert!(ticks.len() >= 4, "{ticks:?}");
        let mut rows = Vec::new();
        for value in &ticks {
            let y = p.y + plot.layout.axis().row_of(*value, p.height);
            assert_eq!(
                label(y).trim(),
                plot.metric.axis_label(*value, plot.layout.axis().step),
                "{value}"
            );
            // The label sits on its grid line.
            assert!(row(&buf, y).contains('\u{2504}'), "{value}");
            rows.push(y);
        }
        rows.dedup();
        assert_eq!(rows.len(), ticks.len(), "no two lines share a row");
        assert_eq!(label(p.y).trim(), "$6");
        assert_eq!(label(p.y + p.height - 1).trim(), "$0");
    }

    #[test]
    fn the_peak_bar_reaches_the_scale_proportionally() {
        // The top of the axis is $5, so $2.5 fills half of a four row plot.
        let s = series(&[2.5, 5.0]);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 10), &s, None);
        let p = plot.layout.plot();
        let h = p.height;
        let col = |i: usize| plot.layout.bar_x(i);
        let filled = |x: u16| {
            (0..h)
                .filter(|r| buf[(x, p.y + h - 1 - r)].symbol() == "\u{2588}")
                .count()
        };
        // The top is the middle of the top row, where the $5 label is: the
        // peak bar has a half block there, and $2.5 ends at half of that scale.
        let scale = usize::from(h) * ROW_EIGHTHS - HALF_ROW;
        assert_eq!(filled(col(1)), usize::from(h) - 1);
        assert_eq!(
            buf[(col(1), p.y)].symbol(),
            EIGHTHS[HALF_ROW - 1].to_string()
        );
        assert_eq!(filled(col(0)), scale / 2 / ROW_EIGHTHS);
    }

    #[test]
    fn a_token_chart_labels_its_grid_in_millions() {
        let mut s = series(&[1.0, 1.0, 1.0]);
        for (point, tokens) in s.iter_mut().zip([150_000_000, 400_000_000, 90_000_000]) {
            point.tokens = tokens;
        }
        let panel = Rect::new(0, 0, 50, 24);
        let plot = Plot::new(panel, &s, Metric::Tokens);
        let mut buf = Buffer::empty(panel);
        let pal = pal();
        let view = View {
            stack: None,
            cursor: None,
            today: s[2].day,
        };
        render(&mut buf, &plot, &s, &view, &pal);
        assert_eq!(plot.layout.axis().max, 400e6);
        let text = screen(&buf);
        for label in ["100M", "200M", "300M", "400M"] {
            assert!(text.contains(label), "{label} missing:\n{text}");
        }
    }

    #[test]
    fn a_bar_is_as_tall_as_its_value_on_the_axis_at_every_height() {
        let costs = [0.4, 1.0, 2.2, 3.7, 4.1, 0.05, 0.0];
        for height in 8..40u16 {
            let (plot, buf) = draw(Rect::new(0, 0, 60, height), &series(&costs), None);
            let p = plot.layout.plot();
            let total = usize::from(p.height) * ROW_EIGHTHS - HALF_ROW;
            for (i, cost) in costs.iter().enumerate() {
                let x = plot.layout.bar_x(i);
                // The eighths drawn in the column of the bar.
                let drawn: usize = (p.y..p.y + p.height)
                    .map(|y| {
                        EIGHTHS
                            .iter()
                            .position(|g| g.to_string() == buf[(x, y)].symbol())
                            .map_or(0, |e| e + 1)
                    })
                    .sum();
                let want = (cost / plot.layout.axis().max * total as f64).round();
                let want = if *cost > 0.0 { want.max(1.0) } else { 0.0 };
                assert_eq!(drawn, want as usize, "height {height}, bar {i}");
            }
        }
    }

    #[test]
    fn a_small_day_still_shows_a_sliver() {
        let s = series(&[0.001, 100.0]);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 10), &s, None);
        let p = plot.layout.plot();
        assert_eq!(buf[(p.x, p.y + p.height - 1)].symbol(), "\u{2581}");
    }

    /// The numbers on the row under the weekdays, as (column, text) pairs.
    fn numbers(buf: &Buffer, plot: &Plot) -> Vec<(usize, String)> {
        let line = row(buf, plot.layout.x_label_row().unwrap());
        let mut out: Vec<(usize, String)> = Vec::new();
        for (at, ch) in line.chars().enumerate() {
            if ch.is_ascii_digit() {
                match out.last_mut() {
                    Some((from, text)) if *from + text.len() == at => text.push(ch),
                    _ => out.push((at, ch.to_string())),
                }
            }
        }
        out
    }

    #[test]
    fn a_week_shows_the_weekday_and_the_day_number_under_it_for_every_bar() {
        // 2026-08-05 is a Wednesday, so the week runs Wed 5 to Tue 11.
        let s = series(&[1.0; 7]);
        let (plot, buf) = draw(Rect::new(0, 0, 60, 14), &s, None);
        let (w, d) = (
            plot.layout.sub_label_row().unwrap(),
            plot.layout.x_label_row().unwrap(),
        );
        assert_eq!(d, w + 1, "the number is directly under the weekday");
        let days = row(&buf, w);
        let nums = row(&buf, d);
        for (name, n) in ["Wed", "Thu", "Fri", "Sat", "Sun", "Mon", "Tue"]
            .into_iter()
            .zip(5..)
        {
            let at = days.find(name).unwrap();
            assert_eq!(nums[at..].split_whitespace().next(), Some(&*n.to_string()));
        }
        assert!(!nums.contains("2026") && !nums.contains("08-"), "{nums}");
    }

    #[test]
    fn a_month_in_a_narrow_panel_shows_fewer_numbers_and_never_a_date() {
        for width in [40, 50, 60, 100] {
            let s = series(&vec![1.0; 31]);
            let (plot, buf) = draw(Rect::new(0, 0, width, 12), &s, None);
            assert_eq!(plot.layout.per(), 1, "{width}");
            let nums = numbers(&buf, &plot);
            let text: Vec<&str> = nums.iter().map(|(_, t)| t.as_str()).collect();
            // 31 days from Aug 5: the first is 5 and the last is Sep 4.
            assert_eq!(text.first(), Some(&"5"), "{width}: {text:?}");
            assert_eq!(text.last(), Some(&"4"), "{width}: {text:?}");
            assert!(text.iter().all(|t| t.len() <= 2), "{width}: {text:?}");
            // A column stays free between two numbers.
            assert!(
                nums.windows(2).all(|w| w[0].0 + w[0].1.len() < w[1].0),
                "{width}: {nums:?}"
            );
            let line = row(&buf, plot.layout.x_label_row().unwrap());
            assert!(!line.contains("2026") && !line.contains("08-"), "{line}");
        }
    }

    #[test]
    fn a_wide_panel_shows_every_day_number_of_a_month() {
        let s = series(&vec![1.0; 31]);
        let (plot, buf) = draw(Rect::new(0, 0, 120, 12), &s, None);
        assert_eq!(numbers(&buf, &plot).len(), 31);
    }

    #[test]
    fn bars_that_hold_several_days_keep_short_date_labels() {
        let s = series(&vec![1.0; 90]);
        let (plot, buf) = draw(Rect::new(0, 0, 60, 12), &s, None);
        assert!(plot.layout.per() > 1);
        let dates = row(&buf, plot.layout.x_label_row().unwrap());
        assert!(dates.contains("08-05"), "{dates}");
    }

    #[test]
    fn a_week_gets_weekday_names_and_a_month_does_not() {
        // 2026-08-05 is a Wednesday.
        // A month in the same panel is too crowded for any weekday row.
        let month = series(&[1.0; 30]);
        let (plot, _) = draw(Rect::new(0, 0, 40, 14), &month, None);
        assert_eq!(plot.layout.sub_label_row(), None);
        let week = series(&[1.0; 7]);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 14), &week, None);
        let y = plot.layout.sub_label_row().unwrap();
        let names: Vec<String> = row(&buf, y)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        assert_eq!(names, ["Wed", "Thu", "Fri", "Sat", "Sun", "Mon", "Tue"]);
        // A short panel has no weekday row.
        let (plot, _) = draw(Rect::new(0, 0, 40, 9), &week, None);
        assert_eq!(plot.layout.sub_label_row(), None);
    }

    #[test]
    fn y_axis_labels_keep_a_blank_column_from_the_box() {
        let s = series(&[1.0, 2.0, 3.0]);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 12), &s, None);
        let p = plot.layout.plot();
        for y in [p.y, p.y + p.height - 1] {
            let line = row(&buf, y);
            let label_start = line.chars().position(|c| c == '$').expect("a label");
            assert!(label_start >= 2, "{line}");
            assert_eq!(buf[(plot.layout.inner().x, y)].symbol(), " ", "{line}");
        }
    }

    #[test]
    fn today_is_marked_in_the_weekday_row() {
        let mut costs = vec![1.0; 7];
        costs[2] = 9.0;
        let s = series(&costs);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 14), &s, None);
        let y = plot.layout.sub_label_row().unwrap();
        let at = |i: usize| &buf[(plot.layout.bar_x(i), y)];
        let pal = pal();
        assert_eq!(at(6).fg, pal.color(pal.hi), "today");
        assert!(at(6).modifier.contains(Modifier::BOLD));
        assert_eq!(at(3).fg, pal.color(pal.inactive));
    }

    #[test]
    fn the_cursor_bar_is_bright_and_its_readout_names_the_day() {
        let s = series(&[1.0, 2.0, 3.0]);
        let (plot, buf) = draw(Rect::new(0, 0, 40, 12), &s, Some(1));
        let p = plot.layout.plot();
        let pal = pal();
        let bottom = p.y + p.height - 1;
        assert_eq!(buf[(plot.layout.bar_x(1), bottom)].fg, pal.color(pal.title));
        assert_ne!(buf[(p.x, bottom)].fg, pal.color(pal.title));
        let readout = readout_at(&plot, 1, s[2].day, 60);
        assert!(readout.contains("Thu 2026-08-06"), "{readout}");
        assert!(readout.contains("$2.00"), "{readout}");
        assert!(readout.contains("1 msgs"), "{readout}");
        let readout = readout_at(&plot, 2, s[2].day, 60);
        assert!(readout.contains("Fri 2026-08-07 today"), "{readout}");
        assert_eq!(readout_at(&plot, 9, s[2].day, 60), "");
    }

    #[test]
    fn the_foot_line_holds_the_totals_and_stays_free_for_a_legend_when_stacked() {
        let area = Rect::new(0, 0, 60, 12);
        let (plot, buf) = draw(area, &series(&[1.0, 2.0]), None);
        let foot = plot.layout.footer_area().unwrap();
        assert_eq!(foot.y, plot.layout.inner().bottom() - 1);
        let line = row(&buf, foot.y);
        assert!(line.trim_start().starts_with("total $3.00  "), "{line}");
        assert!(line.trim_end().ends_with("avg $1.50/day"), "{line}");

        let (plot, buf) = draw_with(area, &two_models(2.0, 1.0), None, Some(&slots()), &pal());
        assert_eq!(row(&buf, plot.layout.footer_area().unwrap().y).trim(), "");
    }

    #[test]
    fn the_readout_drops_parts_that_do_not_fit() {
        let s = series(&[1.0, 2.0]);
        let plot = Plot::new(Rect::new(0, 0, 40, 12), &s, Metric::Cost);
        let bar = &plot.bars[1];
        let full = readout(&plot, bar, true, true, 120);
        assert!(
            full.contains("today peak") && full.contains("opus-5 100%") && full.contains("tok"),
            "{full}"
        );
        let short = readout(&plot, bar, false, false, 24);
        assert_eq!(short, "Thu 2026-08-06  $2.00");
        assert_eq!(readout(&plot, bar, false, false, 8), "Thu 202~");
    }

    #[test]
    fn a_token_chart_leads_with_tokens() {
        let s = series(&[2.0]);
        let plot = Plot::new(Rect::new(0, 0, 40, 12), &s, Metric::Tokens);
        let line = readout(&plot, &plot.bars[0], false, false, 80);
        assert!(line.contains("2.0K tok  $2.00"), "{line}");
        assert!(!line.contains("opus"), "{line}");
    }

    #[test]
    fn the_totals_line_has_total_peak_and_average_and_shrinks_to_fit() {
        let s = series(&[1.0, 6.0, 2.0, 3.0]);
        let plot = Plot::new(Rect::new(0, 0, 40, 12), &s, Metric::Cost);
        assert_eq!(
            stats(plot.metric, &s, FIRST + 3, 80),
            "total $12.00  peak $6.00 on 08-06  avg $3.00/day"
        );
        assert_eq!(
            stats(plot.metric, &s, FIRST + 3, 39),
            "total $12.00  peak $6.00  avg $3.00/day"
        );
        assert_eq!(
            stats(plot.metric, &s, FIRST + 3, 35),
            "total $12.00  peak $6.00  avg $3.00"
        );
        assert_eq!(
            stats(plot.metric, &s, FIRST + 3, 24),
            "total $12.00  peak $6.00"
        );
        assert_eq!(stats(plot.metric, &s, FIRST + 3, 12), "total $12.00");
        assert_eq!(stats(plot.metric, &s, FIRST + 3, 6), "total~");
    }

    #[test]
    fn the_average_counts_only_the_days_that_have_happened() {
        let s = series(&[2.0, 4.0, 0.0, 0.0]);
        let plot = Plot::new(Rect::new(0, 0, 40, 12), &s, Metric::Cost);
        // Today is the second day, so the average is $6 over two days.
        let line = stats(plot.metric, &s, FIRST + 1, 80);
        assert!(line.contains("avg $3.00/day"), "{line}");
        // Before the readout is moved it shows today, not the last day.
        assert_eq!(plot.default_index(FIRST + 1), Some(1));
        assert_eq!(plot.default_index(FIRST + 99), Some(3));
    }

    #[test]
    fn the_chart_draws_at_every_size_without_panicking() {
        let s = series(&vec![1.0; 45]);
        for w in 0..70 {
            for h in 0..22 {
                let panel = Rect::new(0, 0, w, h);
                let (plot, buf) = draw(panel, &s, Some(3));
                if w >= 3 && h >= 3 {
                    assert!(plot.layout.plot().height + 2 <= h, "{w}x{h}");
                }
                assert_eq!(buf.area, panel);
                let _ = Plot::new(panel, &[], Metric::Tokens);
                let _ = draw(panel, &[], None);
            }
        }
    }

    #[test]
    fn a_narrow_panel_drops_the_y_axis_but_keeps_the_bars() {
        let s = series(&[1.0, 2.0, 3.0]);
        let (plot, buf) = draw(Rect::new(0, 0, 14, 10), &s, None);
        assert_eq!(plot.layout.gutter(), 0);
        assert!(screen(&buf).contains('\u{2588}'));
        assert!(!screen(&buf).contains('\u{2524}'));
    }

    #[test]
    fn a_range_wider_than_the_plot_is_added_up_and_the_axis_follows() {
        let s = series(&vec![1.0; 90]);
        let plot = Plot::new(Rect::new(0, 0, 40, 12), &s, Metric::Cost);
        assert_eq!(plot.layout.per(), 3);
        assert_eq!(plot.bars.len(), 30);
        // Each bar holds three $1 days, so the scale reaches past $3.
        assert_eq!(plot.layout.axis().max, 4.0);
        assert_eq!(plot.index_of(FIRST + 7), Some(2));
        assert_eq!(plot.index_of(FIRST + 900), None);
    }

    #[test]
    fn the_peak_index_is_the_tallest_bar_or_none() {
        let s = series(&[1.0, 9.0, 2.0]);
        assert_eq!(
            Plot::new(Rect::new(0, 0, 40, 12), &s, Metric::Cost).peak_index(),
            Some(1)
        );
        let z = series(&[0.0, 0.0]);
        assert_eq!(
            Plot::new(Rect::new(0, 0, 40, 12), &z, Metric::Cost).peak_index(),
            None
        );
    }

    /// Two models, sorted by cost, in slots 2 and 5.
    fn slots() -> Slots {
        let g = |key: &str, cost: f64| crate::aggregate::Group {
            key: key.into(),
            cost_usd: cost,
            ..Default::default()
        };
        Slots::of(&[g("opus", 9.0), g("sonnet", 1.0)], &[])
    }

    fn two_models(opus: f64, sonnet: f64) -> Vec<DayPoint> {
        vec![DayPoint {
            day: FIRST,
            cost_usd: opus + sonnet,
            tokens: 1000,
            messages: 2,
            models: vec![("opus".to_string(), opus), ("sonnet".to_string(), sonnet)],
        }]
    }

    #[test]
    fn a_stacked_bar_gives_the_edge_cell_to_the_larger_model() {
        let slots = slots();
        let pal = pal();
        let series = two_models(2.5, 1.5);
        let (plot, buf) = draw_with(Rect::new(0, 0, 40, 12), &series, None, Some(&slots), &pal);
        let (p, h) = (plot.layout.plot(), plot.layout.plot().height);
        assert_eq!(plot.layout.axis().max, 4.0, "the bar fills the plot");
        let x = plot.layout.bar_x(0);
        let cell = |r: u16| &buf[(x, p.y + h - 1 - r)];
        let opus = pal.color(pal.series[slots.slot("opus")]);
        let sonnet = pal.color(pal.series[slots.slot("sonnet")]);
        assert_ne!(opus, sonnet);
        assert_eq!(cell(0).fg, opus);
        assert_eq!(cell(h - 1).fg, sonnet);
        assert_eq!(cell(h - 1).symbol(), EIGHTHS[HALF_ROW - 1].to_string());
        assert_eq!(cell(h - 2).symbol(), "\u{2588}");
        // Every cell has one color and no background, and the color changes
        // once going up.
        let colors: Vec<_> = (0..h).map(|r| cell(r).fg).collect();
        assert!(colors.windows(2).filter(|w| w[0] != w[1]).count() == 1);
        assert!((0..h).all(|r| cell(r).bg == aekit::tui::ratatui::style::Color::Reset));
    }

    #[test]
    fn a_stacked_bar_has_no_empty_eighth_and_is_as_tall_as_the_plain_bar() {
        let slots = slots();
        for (opus, sonnet) in [(2.5, 1.0), (0.3, 0.2), (1.0, 1.0), (3.3, 0.1), (0.05, 0.04)] {
            for height in 8..40u16 {
                let series = two_models(opus, sonnet);
                let panel = Rect::new(0, 0, 40, height);
                let (plain, a) = draw_with(panel, &series, None, None, &pal());
                let (stacked, b) = draw_with(panel, &series, None, Some(&slots), &pal());
                let p = plain.layout.plot();
                let x = plain.layout.bar_x(0);
                let column = |buf: &Buffer| -> Vec<String> {
                    (p.y..p.y + p.height)
                        .map(|y| buf[(x, y)].symbol().to_string())
                        .filter(|s| s != "\u{2504}")
                        .collect()
                };
                let (plain_col, stacked_col) = (column(&a), column(&b));
                assert_eq!(plain_col, stacked_col, "{opus}+{sonnet} at {height}");
                // From the bottom up: full blocks, then at most one partial
                // block on top.
                let filled: Vec<&String> = stacked_col.iter().filter(|s| *s != " ").collect();
                let (top, below) = filled.split_first().expect("a bar");
                assert!(below.iter().all(|s| *s == "\u{2588}"), "{filled:?}");
                assert!(EIGHTHS.iter().any(|g| g.to_string() == **top));
                assert_eq!(stacked.layout.plot(), plain.layout.plot());
            }
        }
    }

    #[test]
    fn without_color_the_models_are_told_apart_by_pattern() {
        let slots = slots();
        let mono = Theme::Mono.palette(ColorDepth::True);
        let series = two_models(2.0, 2.0);
        let (plot, buf) = draw_with(Rect::new(0, 0, 40, 12), &series, None, Some(&slots), &mono);
        let (p, h) = (plot.layout.plot(), plot.layout.plot().height);
        let x = plot.layout.bar_x(0);
        let low = buf[(x, p.y + h - 1)].symbol().to_string();
        // The top row is a half block, so the pattern shows one row below.
        let high = buf[(x, p.y + 1)].symbol().to_string();
        assert_eq!(low, PATTERNS[slots.slot("opus")].to_string());
        assert_eq!(high, PATTERNS[slots.slot("sonnet")].to_string());
        assert_ne!(low, high);
        assert!(buf
            .content()
            .iter()
            .all(|c| c.fg == aekit::tui::ratatui::style::Color::Reset));
    }

    #[test]
    fn a_stacked_chart_draws_at_every_size_without_panicking() {
        let slots = slots();
        let series: Vec<DayPoint> = (0..40)
            .map(|d| DayPoint {
                day: FIRST + d,
                ..two_models(1.0 + (d % 5) as f64, 0.5)[0].clone()
            })
            .collect();
        for w in 0..60 {
            for h in 0..16 {
                let _ = draw_with(
                    Rect::new(0, 0, w, h),
                    &series,
                    Some(2),
                    Some(&slots),
                    &pal(),
                );
            }
        }
    }

    fn hours(costs: &[f64]) -> Vec<DayPoint> {
        const START: i64 = 1_788_393_600;
        const HOUR_SECONDS: i64 = 3_600;
        costs
            .iter()
            .enumerate()
            .map(|(i, c)| DayPoint {
                day: START + i as i64 * HOUR_SECONDS,
                cost_usd: *c,
                tokens: 10,
                messages: usize::from(*c > 0.0),
                models: vec![("opus".to_string(), *c)],
            })
            .collect()
    }

    #[test]
    fn an_hour_chart_has_a_bar_per_hour_and_no_weekday_row() {
        // Arrange
        crate::tz::set(crate::tz::Zone::Utc);
        let series = hours(&[0.0; 24]);

        // Act
        let plot = Plot::hourly(Rect::new(0, 0, 80, 14), &series);

        // Assert
        assert_eq!(plot.bars.len(), 24);
        assert_eq!(plot.layout.per(), 1);
        assert_eq!(plot.scale, Scale::Hours);
        assert!(plot.layout.sub_label_row().is_none());
        assert!(plot.layout.x_label_row().is_some());
    }

    #[test]
    fn the_hour_labels_read_the_clock_of_the_zone() {
        crate::tz::set(crate::tz::Zone::Utc);

        assert_eq!(hour_label(1_788_393_600), "00:00");
        assert_eq!(hour_label(1_788_393_600 + 14 * 3_600), "14:00");
        assert_eq!(hour_number(1_788_393_600), "");
        assert_eq!(hour_number(1_788_393_600 + 9 * 3_600), "9");
    }

    #[test]
    fn the_hour_totals_name_the_hour_of_the_peak() {
        // Arrange
        crate::tz::set(crate::tz::Zone::Utc);
        let mut costs = [0.0; 24];
        costs[14] = 3.0;
        costs[23] = 1.0;
        let series = hours(&costs);

        // Act
        let stats = hour_stats(&series, 80);
        let narrow = hour_stats(&series, 10);

        // Assert
        assert_eq!(stats, "total $4.00  peak $3.00 at 14:00");
        assert_eq!(narrow.chars().count(), 10);
    }

    #[test]
    fn an_hour_chart_draws_the_hour_numbers_under_the_bars() {
        // Arrange
        crate::tz::set(crate::tz::Zone::Utc);
        let mut costs = [0.0; 24];
        costs[5] = 2.0;
        let series = hours(&costs);
        let area = Rect::new(0, 0, 100, 14);
        let plot = Plot::hourly(area, &series);
        let mut buf = Buffer::empty(area);
        let pal = Theme::Standard.palette(ColorDepth::True);
        let view = View {
            stack: None,
            cursor: None,
            today: -1,
        };

        // Act
        render(&mut buf, &plot, &series, &view, &pal);

        // Assert
        let y = plot.layout.x_label_row().unwrap();
        let row: String = (0..area.width)
            .map(|x| buf[(x, y)].symbol().to_string())
            .collect();
        assert!(row.contains('0') && row.contains("23"), "{row}");
    }
}
