// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Burn-up panel: how much of one limit is used over its period. aekit
//! draws the chart; this module words it: the scale, the dates, the title,
//! the legend, the crossings and the rate limit lines under the plot, and
//! turns a `Burnup` into the numbers aekit draws from. In a short panel the
//! lines under the plot go first: the rate limits, the legend, the
//! crossings, then the dates.

use super::data::Data;
use super::fmt::{axis_money, fit, month_day, WEEKDAYS};
use super::icon::Icon;
use super::theme::{Ink, Palette, PaletteExt};
use crate::burnup::{Basis, Burnup, CUTOFF_PCTS};
use crate::limits::{CrossState, LimitPeriod, Unit};
use crate::query::weekday;
use aekit::tui::charts::burnup::legend_glyphs;
use aekit::tui::charts::{BurnUp, BurnUpData, Crossing, Curve, UnderLine};
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::style::Style;
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Padding;
use aekit::tui::ratatui::Frame;
use aekit::tui::widgets::{self, Panel};

/// The plot rows that must stay before the crossings, the legend, then the
/// rate limits get a line.
const CROSSING_PLOT_ROWS: usize = 3;
const LEGEND_PLOT_ROWS: usize = 4;
const RATE_PLOT_ROWS: usize = 5;
/// The thresholds the session charts draw, in percent of the limit.
pub(super) const NEAR: f64 = 80.0;
pub(super) const PERCENT: f64 = 100.0;
/// The share of the limit that gets a label between zero and the limit.
pub(super) const HALF_SHARE: f64 = 0.5;
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_WEEK: i64 = 7 * SECONDS_PER_DAY;
/// The reference lines set one dot in this many.
pub(super) const NEAR_STEP: usize = 2;
pub(super) const HALF_STEP: usize = 4;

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
    let glyphs = legend_glyphs();
    let used = match b.unit {
        Unit::Dollars => "spent",
        Unit::Percent => "used",
    };
    let mut parts = vec![
        format!(
            "{} {used}",
            if dots { glyphs.used_dots } else { glyphs.used }
        ),
        format!("{} projected", glyphs.projection),
    ];
    if b.limit.is_some() {
        parts.push(format!(
            "{} limit  {} 80%  {} 50%",
            glyphs.limit, glyphs.near, glyphs.half
        ));
        parts.push(format!("{} crossing", glyphs.marker));
    }
    if b.billed.is_some() {
        parts.push(format!("{} reported by Claude", glyphs.billed));
    }
    if !b.rate_limited.is_empty() {
        parts.push(format!("{} rate limited", glyphs.marked));
    }
    parts.join("  ")
}

fn style(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

/// What a dot of a session chart draws. The order of the variants only picks
/// the role among dots of one layer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Dot {
    /// The used area at this whole percent of the limit.
    Used(u8),
    Half,
    Near,
}

impl Dot {
    pub(super) fn ink(self, pal: &Palette) -> Ink {
        match self {
            Dot::Used(pct) => pal.usage_ink(f64::from(pct)),
            Dot::Half | Dot::Near => pal.track,
        }
    }

    /// The style of a cell of the fill. A full cell gets a wash of its color,
    /// so the area reads as one shape on a light ground.
    pub(super) fn cell_style(self, ch: char, pal: &Palette) -> Style {
        let ink = self.ink(pal);
        let washed = matches!(self, Dot::Used(_)) && ch == legend_glyphs().used_dots;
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

/// Whether the plot may use Braille dots: the terminal shows symbols (the
/// icon is not off), the theme has color, and `AETOP_DOTS=0` was not set for
/// a font that draws Braille badly.
pub fn braille_ok(icon: Icon, mono: bool, dots_off: bool) -> bool {
    icon != Icon::Off && !mono && !dots_off
}

/// What aekit draws from for one burn-up: the used amount over time, owned
/// here so `BurnUpData` can borrow it.
struct Series {
    points: Vec<(i64, f64)>,
    /// The seconds a new day starts, for a dollar limit that adds up by day.
    day_starts: Vec<i64>,
    crossings: Vec<Crossing>,
}

impl Series {
    fn of(b: &Burnup) -> Series {
        let (points, day_starts) = match b.basis {
            Basis::Daily => {
                let first = b.zone.day_of(b.start);
                let days = (1..=b.actual.len() as i64).map(|i| b.zone.day_start(first + i));
                (b.actual.iter().map(|v| (0, *v)).collect(), days.collect())
            }
            Basis::Readings | Basis::Line => (b.points.clone(), Vec::new()),
        };
        let crossings = b
            .crossings
            .iter()
            .filter_map(|c| match c.state {
                CrossState::Crossed { at } | CrossState::Projected { at } => {
                    Some(Crossing { at, level: c.pct })
                }
                CrossState::Beyond { .. } | CrossState::Unknown => None,
            })
            .collect();
        Series {
            points,
            day_starts,
            crossings,
        }
    }

    fn data<'a>(&'a self, b: &'a Burnup) -> BurnUpData<'a> {
        BurnUpData {
            start: b.start,
            end: b.end,
            now: b.now,
            points: &self.points,
            curve: match b.basis {
                Basis::Daily => Curve::Steps(&self.day_starts),
                Basis::Readings | Basis::Line => Curve::Line,
            },
            total: b.total,
            billed: b.billed,
            projected_end: b.projected_end,
            limit: b.limit,
            thresholds: &CUTOFF_PCTS,
            crossings: &self.crossings,
            marked: &b.rate_limited,
        }
    }
}

/// The burn-up chart of `known`, or of nothing when no burn-up is known, in a
/// plot area with the lines under it the panel has room for.
fn chart<'a>(
    data: &'a BurnUpData<'a>,
    known: Option<&'a Burnup>,
    shown: &'a Burnup,
    pal: &Palette,
    dots: bool,
) -> BurnUp<'a> {
    let pal = *pal;
    let quiet =
        move |text: String, room: usize| Line::styled(fit(&text, room), style(&pal, pal.inactive));
    let mut under = Vec::new();
    if let Some(b) = known {
        under.push(UnderLine::new(0, CROSSING_PLOT_ROWS, move |room| {
            crossing_line(b, &pal, room)
        }));
    }
    // The dots need no legend: the title says what is charted and the line of
    // crossings names the cutoffs.
    if !dots || shown.billed.is_some() || !shown.rate_limited.is_empty() {
        under.push(UnderLine::new(1, LEGEND_PLOT_ROWS, move |room| {
            quiet(legend(shown, dots), room)
        }));
    }
    if let Some(text) = shown.rate_limited_line() {
        under.push(UnderLine::new(2, RATE_PLOT_ROWS, move |room| {
            quiet(text.clone(), room)
        }));
    }
    BurnUp::new(data)
        .palette(pal)
        .braille(dots)
        .value_label(|value| axis(shown, value))
        .time_label(move |at| known.map_or_else(String::new, |b| axis_date(b, at)))
        .under_lines(under)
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
    screen.render_widget(block, area);
    let width = inner.width.saturating_sub(Panel::padding(area).right);
    let empty = empty_chart();
    let shown = b.unwrap_or(&empty);
    let series = Series::of(shown);
    let data = series.data(shown);
    screen.render_widget(&chart(&data, b, shown, pal, dots), Rect { width, ..inner });
}

pub fn render(frame: &mut Frame, area: Rect, data: &Data, pal: &Palette, dots: bool) {
    render_burnup(frame, area, data.limits.charted(), pal, dots);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::{Limit, Origin};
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
        let full = legend_glyphs().used_dots;

        assert!(ground(Theme::Light, used, full).is_some());
        assert_eq!(ground(Theme::Light, used, '\u{28c0}'), None);
        assert_eq!(ground(Theme::Standard, used, full), None);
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

    /// A monthly dollar limit with a steady daily spend.
    fn month() -> Burnup {
        const DAY: i64 = 86_400;
        const DAYS: i64 = 20;
        const DAILY_USD: f64 = 26.0;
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
            limit: 600.0,
            start: 0,
            end: 30 * DAY,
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
    fn a_dollar_limit_starts_a_new_step_at_each_day_after_the_first() {
        // Arrange
        let b = month();

        // Act
        let series = Series::of(&b);

        // Assert
        assert_eq!(series.points.len(), b.actual.len());
        assert_eq!(series.day_starts.len(), b.actual.len());
        assert_eq!(series.day_starts[0], 86_400);
        assert!(series.day_starts.windows(2).all(|w| w[1] - w[0] == 86_400));
    }

    #[test]
    fn a_daily_basis_draws_steps_and_readings_draw_a_line() {
        // Arrange
        let daily = month();
        let readings = Burnup {
            basis: Basis::Readings,
            ..month()
        };

        // Act
        let daily_series = Series::of(&daily);
        let readings_series = Series::of(&readings);

        // Assert
        assert!(matches!(daily.basis, Basis::Daily));
        assert!(matches!(daily_series.data(&daily).curve, Curve::Steps(_)));
        assert!(matches!(readings_series.data(&readings).curve, Curve::Line));
    }

    #[test]
    fn only_a_crossed_or_projected_line_is_marked_on_the_plot() {
        // Arrange
        let b = month();
        let reached = b
            .crossings
            .iter()
            .filter(|c| {
                matches!(
                    c.state,
                    CrossState::Crossed { .. } | CrossState::Projected { .. }
                )
            })
            .count();

        // Act
        let series = Series::of(&b);

        // Assert
        assert_eq!(series.crossings.len(), reached);
    }
}
