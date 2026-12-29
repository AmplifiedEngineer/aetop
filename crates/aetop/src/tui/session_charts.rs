// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The large form of the Session details panel: the context over the life of
//! the session with its compactions, bars for the figures that have a natural
//! limit, where the money went, and the costliest prompts.

use super::burnup::{Dot, HALF_SHARE, HALF_STEP, NEAR, NEAR_STEP, PERCENT};
use super::fmt::{compact, fit, money, month_day, percent, WEEKDAYS};
use super::panels::{age, short_model, METER, METER_THIN};
use super::session_details::{
    day_and_time, listed, prompts_or_note, span, Activity, SessionDetails, Use, PROMPTS_ROWS,
};
use super::session_insights;
use super::theme::{Ink, Palette, PaletteExt, Rgb};
use crate::aggregate::date_key;
use crate::query::{clock, day_of, weekday};
use aekit::tui::charts::DotGrid;
use aekit::tui::charts::ROW_EIGHTHS;
use aekit::tui::ratatui::layout::{Constraint, Layout, Rect};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;

/// The smallest panel that holds every part.
const MIN_WIDTH: u16 = 90;
const MIN_HEIGHT: u16 = 30;

const CHART_ROWS: std::ops::RangeInclusive<u16> = 5..=9;
/// The rows of a chart beside its plot: the title, the arrows and the days.
const CHART_FRAME: u16 = 3;
/// The columns of the labels left of the plot.
const AXIS: u16 = 6;
const GAUGE_ROWS: u16 = 3;
const GAUGE_GAP: u16 = 4;
const TABLE_ROWS: u16 = 8;
/// The fewest rows for tips: the heading and one tip.
const TIPS_ROWS: u16 = 4;
const TABLE_GAP: u16 = 3;
/// The columns of the name and of the figure of a table row.
const NAME: usize = 13;
const FIGURE: usize = 9;

/// A pause longer than this counts as this long, so a night off does not take
/// most of the chart.
const IDLE: i64 = 600;
/// The scales of a context, the first that holds the session wins. The colour
/// follows the share of the scale, so a small session stays calm.
const SCALES: [u64; 4] = [200_000, 500_000, 1_000_000, 2_000_000];
/// A smaller share of the cost would show as 0%.
const SMALLEST_SHARE: f64 = 0.005;

const ARROW: &str = "\u{25bc}";
const HALF: &str = "\u{2584}";
const LOW: &str = "\u{2581}";
const EIGHTHS: [&str; 9] = [
    " ", "\u{2581}", "\u{2582}", "\u{2583}", "\u{2584}", "\u{2585}", "\u{2586}", "\u{2587}",
    "\u{2588}",
];

pub(super) fn fits(inner: Rect) -> bool {
    inner.width >= MIN_WIDTH && inner.height >= MIN_HEIGHT
}

fn fg(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

fn bold() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

fn quiet(pal: &Palette, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), fg(pal, pal.inactive))
}

/// The top of the scale for a context of at most `peak` tokens.
fn scale_of(peak: u64) -> u64 {
    SCALES.into_iter().find(|t| *t >= peak).unwrap_or(peak)
}

/// How much of the scale a context takes, in percent.
fn percent_of(tokens: u64, top: u64) -> f64 {
    tokens as f64 / top.max(1) as f64 * PERCENT
}

/// The colour `t` of the way from one ink to the other. Inks without a known
/// colour do not mix, and the second one stands for both.
fn blend(from: Ink, to: Ink, t: f64) -> Ink {
    let (Ink::Rgb(a), Ink::Rgb(b)) = (from, to) else {
        return to;
    };
    let mix = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
    Ink::Rgb(Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2)))
}

/// The time a session worked, laid over the columns of a chart.
struct Timeline {
    /// Each message with the working seconds before it.
    marks: Vec<(i64, i64)>,
}

impl Timeline {
    fn new(uses: &[Use]) -> Timeline {
        let mut worked = 0;
        let mut before = None;
        let marks = uses
            .iter()
            .map(|u| {
                worked += before.map_or(0, |b: i64| (u.at - b).clamp(0, IDLE));
                before = Some(u.at);
                (u.at, worked)
            })
            .collect();
        Timeline { marks }
    }

    /// The column of time `at` in a chart of `width` columns.
    fn column(&self, at: i64, width: usize) -> usize {
        let total = self.marks.last().map_or(0, |(_, worked)| *worked);
        let i = self.marks.partition_point(|(t, _)| *t <= at);
        let worked = i.checked_sub(1).map_or(0, |i| self.marks[i].1);
        if total == 0 {
            return 0;
        }
        let share = worked as f64 / total as f64;
        ((share * width as f64) as usize).min(width.saturating_sub(1))
    }
}

/// The largest context in each column. A column without a message keeps the
/// context of the one before it.
fn levels(points: &[(i64, u64)], time: &Timeline, width: usize) -> Vec<u64> {
    let mut out = vec![0; width];
    for (at, tokens) in points {
        let slot = &mut out[time.column(*at, width)];
        *slot = (*slot).max(*tokens);
    }
    let mut last = points.first().map_or(0, |(_, tokens)| *tokens);
    for slot in &mut out {
        if *slot == 0 {
            *slot = last;
        }
        last = *slot;
    }
    out
}

/// A figure of the scale, in whole thousands and without a decimal of zero.
fn tick(tokens: u64) -> String {
    const THOUSAND: u64 = 1_000;
    let whole = (tokens + THOUSAND / 2) / THOUSAND * THOUSAND;
    compact(whole).replace(".0", "")
}

/// The context as dots, each column in the colour of its size, over dotted
/// lines at half and at 80 percent of the scale. This is how the Burn-up chart
/// draws a limit.
fn dot_rows(
    points: &[(i64, u64)],
    time: &Timeline,
    width: usize,
    rows: usize,
    top: u64,
    pal: &Palette,
) -> Vec<Vec<Span<'static>>> {
    let mut fill = DotGrid::new(width, rows);
    let mut lines = DotGrid::new(width, rows);
    let height = fill.dot_height();
    let below_top = |percent: f64| {
        let dots = (percent / PERCENT * height as f64).round() as usize;
        height - dots.min(height)
    };
    for (percent, step, dot) in [
        (NEAR, NEAR_STEP, Dot::Near),
        (HALF_SHARE * PERCENT, HALF_STEP, Dot::Half),
    ] {
        for x in (0..lines.dot_width()).step_by(step) {
            lines.set(x, below_top(percent), dot);
        }
    }
    let columns = levels(points, time, fill.dot_width());
    for (x, tokens) in columns.into_iter().enumerate().filter(|(_, t)| *t > 0) {
        let percent = percent_of(tokens, top);
        let from = below_top(percent).min(height - 1);
        fill.fill_column(x, from, height - 1, Dot::used(percent));
    }
    let cell = |col, row| match fill.cell(col, row).or_else(|| lines.cell(col, row)) {
        Some((ch, dot)) => Span::styled(ch.to_string(), dot.cell_style(ch, pal)),
        None => Span::raw(" "),
    };
    (0..rows)
        .map(|row| (0..width).map(|col| cell(col, row)).collect())
        .collect()
}

/// The same area in solid glyphs, for a terminal that cannot show the dots.
fn solid_rows(
    points: &[(i64, u64)],
    time: &Timeline,
    width: usize,
    rows: usize,
    top: u64,
    pal: &Palette,
) -> Vec<Vec<Span<'static>>> {
    let steps = (rows * ROW_EIGHTHS) as f64;
    let columns: Vec<(usize, Ink)> = levels(points, time, width)
        .into_iter()
        .map(|tokens| {
            let percent = percent_of(tokens, top);
            let height = (percent / PERCENT * steps).round() as usize;
            let ink = Dot::used(percent).ink(pal);
            (height.max(usize::from(tokens > 0)), ink)
        })
        .collect();
    (0..rows)
        .map(|row| {
            let below = (rows - 1 - row) * ROW_EIGHTHS;
            let cell = |(height, ink): &(usize, Ink)| {
                let filled = height.saturating_sub(below).min(ROW_EIGHTHS);
                Span::styled(EIGHTHS[filled], fg(pal, *ink))
            };
            columns.iter().map(cell).collect()
        })
        .collect()
}

/// The context over time, an arrow over each compaction, and the days.
fn context_chart(
    d: &SessionDetails,
    points: &[(i64, u64)],
    compactions: &[i64],
    area: Rect,
    dots: bool,
    pal: &Palette,
) -> Vec<Line<'static>> {
    let width = usize::from(area.width.saturating_sub(AXIS));
    let rows = usize::from(area.height.saturating_sub(CHART_FRAME));
    let time = Timeline::new(&d.uses);
    let peak = points.iter().map(|(_, t)| *t).max().unwrap_or(0);
    let top = scale_of(peak);

    let note = "tokens the agent rereads with each message";
    let count = match compactions.len() {
        0 => "no compaction".to_string(),
        1 => format!("{ARROW} 1 compaction"),
        n => format!("{ARROW} {n} compactions"),
    };
    let title = "Context  ";
    let used = title.len() + note.len() + count.chars().count();
    let gap = usize::from(area.width).saturating_sub(used);
    let mark = fg(pal, pal.series[2]);
    let mut out = vec![Line::from(vec![
        Span::styled(title, bold()),
        quiet(pal, format!("{note}{}", " ".repeat(gap))),
        Span::styled(count, fg(pal, pal.warn)),
    ])];

    let mut arrows = vec![" "; width];
    for at in compactions {
        // The drop shows with the first message after the compaction.
        let next = points.partition_point(|(t, _)| t <= at);
        let shown = points.get(next).map_or(*at, |(t, _)| *t);
        arrows[time.column(shown, width)] = ARROW;
    }
    let axis = usize::from(AXIS);
    out.push(Line::from(vec![
        Span::raw(" ".repeat(axis)),
        Span::styled(arrows.concat(), mark),
    ]));

    let plot = if dots {
        dot_rows(points, &time, width, rows, top, pal)
    } else {
        solid_rows(points, &time, width, rows, top, pal)
    };
    for (row, mut cells) in plot.into_iter().enumerate() {
        let label = match row {
            0 => tick(top),
            _ if row == rows - 1 => "0".to_string(),
            _ if row == rows / 2 => tick(top / 2),
            _ => String::new(),
        };
        cells.insert(0, quiet(pal, format!("{:>1$} ", label, axis - 1)));
        out.push(Line::from(cells));
    }
    out.push(Line::from(quiet(
        pal,
        format!("{}{}", " ".repeat(axis), times(&d.uses, &time, width)),
    )));
    out
}

/// The days under the chart, or the hours of a session of one day.
fn times(uses: &[Use], time: &Timeline, width: usize) -> String {
    let one_day = by_day(uses).len() < 2;
    let mut out = String::new();
    let mut last = String::new();
    for u in uses {
        let label = if one_day {
            format!("{}:00", &clock(u.at)[..2])
        } else {
            month_day(&date_key(day_of(u.at)))
        };
        if label == last {
            continue;
        }
        let column = time.column(u.at, width);
        let free = out.is_empty() || column > out.len();
        if free && column + label.len() <= width {
            out = format!("{out:<column$}{label}");
            last = label;
        }
    }
    out
}

/// The cost of each day, oldest first.
fn by_day(uses: &[Use]) -> Vec<(i64, f64)> {
    let mut out: Vec<(i64, f64)> = Vec::new();
    for u in uses {
        let day = day_of(u.at);
        match out.last_mut() {
            Some((of, cost)) if *of == day => *cost += u.cost_usd,
            _ => out.push((day, u.cost_usd)),
        }
    }
    out
}

/// One figure with a bar that fills up to its share.
struct Gauge {
    name: &'static str,
    figure: String,
    note: String,
    share: f64,
    /// The ink of the bar at a share of its width.
    ink: Box<dyn Fn(f64) -> Ink>,
}

impl Gauge {
    fn lines(&self, width: usize, pal: &Palette) -> Vec<Line<'static>> {
        let gap = width.saturating_sub(self.name.len() + self.figure.chars().count());
        let on = ((self.share.clamp(0.0, 1.0) * width as f64).round() as usize)
            .max(usize::from(self.share > 0.0));
        let last = width.saturating_sub(1).max(1) as f64;
        let mut bar: Vec<Span> = (0..on)
            .map(|i| Span::styled(HALF, fg(pal, (self.ink)(i as f64 / last))))
            .collect();
        let rest = if pal.mono { LOW } else { HALF };
        bar.push(Span::styled(rest.repeat(width - on), fg(pal, pal.track)));
        vec![
            Line::from(vec![
                Span::raw(format!("{}{}", self.name, " ".repeat(gap))),
                Span::styled(self.figure.clone(), bold()),
            ]),
            Line::from(bar),
            Line::from(quiet(pal, fit(&self.note, width))),
        ]
    }
}

fn gauges(
    d: &SessionDetails,
    points: &[(i64, u64)],
    activity: Option<&Activity>,
    pal: &Palette,
) -> Vec<Gauge> {
    let (hi, live, cool, rose) = (pal.hi, pal.live, pal.series[2], pal.series[1]);
    let now = points.last().map_or(0, |(_, t)| *t);
    let peak = points.iter().map(|(_, t)| *t).max().unwrap_or(0);
    let top = scale_of(peak);
    let heat = *pal;
    let mut out = vec![Gauge {
        name: "Context now",
        figure: compact(now),
        note: format!("of {}, peak {}", tick(top), compact(peak)),
        share: percent_of(now, top) / PERCENT,
        ink: Box::new(move |t| heat.usage_ink(t * PERCENT)),
    }];
    out.push(Gauge {
        name: "Cache hit",
        figure: percent(d.cache_hit()),
        note: "of the prompt tokens".to_string(),
        share: d.cache_hit(),
        ink: Box::new(move |t| blend(hi, live, t)),
    });
    let total = d.paid.total();
    if total > 0.0 {
        let share = d.paid.output / total;
        out.push(Gauge {
            name: "Spent on answers",
            figure: percent(share),
            note: "the rest is context".to_string(),
            share,
            ink: Box::new(move |t| blend(cool, rose, t)),
        });
    }
    if let Some((a, failed)) = activity.and_then(|a| Some((a, a.failed?))) {
        let calls = a.calls();
        if calls > 0 {
            let share = 1.0 - failed.min(calls) as f64 / calls as f64;
            out.push(Gauge {
                name: "Tools that worked",
                figure: percent(share),
                note: format!("{failed} of {calls} failed"),
                share,
                ink: Box::new(move |t| blend(hi, live, t)),
            });
        }
    }
    out
}

/// A table row: a name, a cost and its share of `of` as a line.
fn row(name: &str, cost: f64, of: f64, ink: Ink, width: usize, pal: &Palette) -> Line<'static> {
    let meter = width.saturating_sub(NAME + FIGURE + 2);
    let share = if of > 0.0 { cost / of } else { 0.0 };
    let on = ((share * meter as f64).round() as usize).min(meter);
    Line::from(vec![
        Span::raw(format!("{:<NAME$}", fit(name, NAME - 1))),
        Span::styled(format!("{:>FIGURE$}  ", money(cost)), bold()),
        Span::styled(METER.repeat(on), fg(pal, ink)),
        Span::styled(METER_THIN.repeat(meter - on), fg(pal, pal.track)),
    ])
}

fn title(text: &str) -> Line<'static> {
    Line::from(Span::styled(text.to_string(), bold()))
}

/// The cost of each day, or of each hour of a session of one day. The newest
/// ones get a row each and the others share the first.
fn when_table(d: &SessionDetails, width: usize, pal: &Palette) -> Vec<Line<'static>> {
    let days = by_day(&d.uses);
    let (name, mut parts): (&str, Vec<(String, f64)>) = if days.len() > 1 {
        let label = |day: i64| format!("{} {}", WEEKDAYS[weekday(day)], month_day(&date_key(day)));
        (
            "Cost by day",
            days.iter().map(|(d, c)| (label(*d), *c)).collect(),
        )
    } else {
        let mut hours: Vec<(String, f64)> = Vec::new();
        for u in &d.uses {
            let hour = format!("{}:00", &clock(u.at)[..2]);
            match hours.last_mut() {
                Some((of, cost)) if *of == hour => *cost += u.cost_usd,
                _ => hours.push((hour, u.cost_usd)),
            }
        }
        ("Cost by hour", hours)
    };
    let room = usize::from(TABLE_ROWS) - 1;
    if parts.len() > room {
        let old = parts.len() + 1 - room;
        let cost = parts.drain(..old).map(|(_, cost)| cost).sum();
        parts.insert(0, (format!("{old} earlier"), cost));
    }
    let most = parts.iter().map(|(_, cost)| *cost).fold(0.0, f64::max);
    let mut out = vec![title(name)];
    out.extend(
        parts
            .iter()
            .map(|(n, c)| row(n, *c, most, pal.hi, width, pal)),
    );
    out
}

fn paid_table(d: &SessionDetails, width: usize, pal: &Palette) -> Vec<Line<'static>> {
    let total = d.paid.total();
    let kinds = [
        ("cache writes", d.paid.cache_write, pal.warn),
        ("rereading", d.paid.cache_read, pal.series[1]),
        ("new input", d.paid.input, pal.live),
        ("answers", d.paid.output, pal.hi),
    ];
    let mut out = vec![title("What you paid for")];
    // Claude Code sends almost all input through the cache.
    let shown = |cost: f64| cost > 0.0 && cost / total >= SMALLEST_SHARE;
    for (name, cost, ink) in kinds.into_iter().filter(|(_, cost, _)| shown(*cost)) {
        out.push(row(name, cost, total, ink, width, pal));
    }
    if d.unpriced > 0 {
        out.push(Line::from(quiet(
            pal,
            format!("{} without a price", d.unpriced),
        )));
    }
    if d.breaks.count > 0 {
        let s = if d.breaks.count == 1 { "" } else { "s" };
        let text = format!("! {} long break{s} lost the cache", d.breaks.count);
        out.push(Line::default());
        out.push(Line::from(Span::styled(
            fit(&text, width),
            fg(pal, pal.warn),
        )));
        let share = percent(d.breaks.cost_usd / d.cost_usd.max(f64::MIN_POSITIVE));
        let cost = format!("  {} to rebuild, {share}", money(d.breaks.cost_usd));
        out.push(Line::from(quiet(pal, fit(&cost, width))));
    }
    out
}

fn models_table(
    d: &SessionDetails,
    activity: Option<&Activity>,
    width: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    const LABEL: usize = 8;
    let tools: &[(String, u64)] = activity.map_or(&[], |a| &a.tools);
    let lists = [
        ("agents", &d.agents[..]),
        ("skills", &d.skills),
        ("tools", tools),
    ];
    let lists: Vec<_> = lists.into_iter().filter(|(_, l)| !l.is_empty()).collect();
    let mut out = vec![title("Models")];
    let room = usize::from(TABLE_ROWS) - 1 - lists.len();
    for (i, m) in d.models.iter().take(room).enumerate() {
        let ink = pal.series[i % pal.series.len()];
        out.push(row(
            short_model(&m.model),
            m.cost_usd,
            d.cost_usd,
            ink,
            width,
            pal,
        ));
    }
    for (name, calls) in lists {
        out.push(Line::from(vec![
            quiet(pal, format!("{name:<LABEL$}")),
            Span::raw(listed(calls, width.saturating_sub(LABEL))),
        ]));
    }
    out
}

fn heading(
    d: &SessionDetails,
    activity: Option<&Activity>,
    now: i64,
    width: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    let when = format!(
        "{}, last {} ago, over {}",
        day_and_time(d.first),
        age(now - d.last),
        span(d.last - d.first)
    );
    let room = width.saturating_sub(when.len() + 2);
    let repo = fit(&d.repo, room);
    let branch = fit(&d.branch, room.saturating_sub(repo.chars().count() + 2));
    let gap = width.saturating_sub(repo.chars().count() + 2 + branch.chars().count() + when.len());
    let count = |n: u64, one: &'static str, more: &'static str| {
        (n.to_string(), if n == 1 { one } else { more })
    };
    let mut figures = vec![(money(d.cost_usd), "cost")];
    if let Some(a) = activity.filter(|a| !a.prompts.is_empty()) {
        let prompts = a.prompts.len();
        figures.push((money(d.cost_usd / prompts as f64), "a prompt"));
        figures.push(count(prompts as u64, "prompt", "prompts"));
    }
    figures.push(count(d.messages as u64, "message", "messages"));
    if let Some(a) = activity.filter(|a| a.calls() > 0) {
        figures.push(count(a.calls(), "tool call", "tool calls"));
    }
    figures.push((compact(d.output_tokens), "output"));
    let cell = width / figures.len();
    let mut stats = Vec::new();
    for (figure, name) in figures {
        let pad = cell.saturating_sub(figure.chars().count() + 1);
        stats.push(Span::styled(figure, bold()));
        stats.push(quiet(pal, format!(" {name:<pad$}")));
    }
    vec![
        Line::from(vec![
            Span::styled(repo, bold()),
            quiet(pal, format!("  {branch}{}{when}", " ".repeat(gap))),
        ]),
        Line::default(),
        Line::from(stats),
    ]
}

/// Draws every part. The chart and the prompts share the rows the others leave.
pub(super) fn render(
    screen: &mut Frame,
    inner: Rect,
    d: &SessionDetails,
    loaded: Option<&Result<Activity, String>>,
    now: i64,
    dots: bool,
    pal: &Palette,
) {
    const HEADING_ROWS: u16 = 3;
    const GAPS: u16 = 4;
    let activity = loaded.and_then(|a| a.as_ref().ok());
    // The sizes come from the panel alone, so a part never moves when another
    // session is selected.
    let fixed = HEADING_ROWS + CHART_FRAME + GAUGE_ROWS + TABLE_ROWS + GAPS;
    let spare = inner.height.saturating_sub(fixed + PROMPTS_ROWS as u16);
    let chart = (spare / 2).clamp(*CHART_ROWS.start(), *CHART_ROWS.end());
    let [head, _, context, _, bars, _, tables, _, below] = Layout::vertical([
        Constraint::Length(HEADING_ROWS),
        Constraint::Length(1),
        Constraint::Length(CHART_FRAME + chart),
        Constraint::Length(1),
        Constraint::Length(GAUGE_ROWS),
        Constraint::Length(1),
        Constraint::Length(TABLE_ROWS),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(inner);
    let (prompts, tips_area) = prompts_and_tips(below);
    let tips = |area: Rect| {
        let lines = |i| session_insights::lines(i, now, area.width.into(), area.height.into(), pal);
        d.insights.as_ref().map_or_else(Vec::new, lines)
    };
    let mut put = |text: Vec<Line<'static>>, area: Rect| {
        screen.render_widget(Paragraph::new(text), area);
    };

    let every: Vec<(i64, u64)> = d.uses.iter().map(|u| (u.at, u.prompt_tokens)).collect();
    let points = match activity {
        Some(a) if !a.context.is_empty() => &a.context,
        _ => &every,
    };
    let compactions = activity.map_or(&[][..], |a| &a.compactions);
    put(heading(d, activity, now, head.width.into(), pal), head);
    put(
        context_chart(d, points, compactions, context, dots, pal),
        context,
    );

    let gauges = gauges(d, points, activity, pal);
    let cells = Layout::horizontal(vec![Constraint::Fill(1); gauges.len()])
        .spacing(GAUGE_GAP)
        .split(bars);
    for (gauge, area) in gauges.iter().zip(cells.iter()) {
        put(gauge.lines(area.width.into(), pal), *area);
    }

    let [days, paid, models] = Layout::horizontal([Constraint::Fill(1); 3])
        .spacing(TABLE_GAP)
        .areas(tables);
    put(when_table(d, days.width.into(), pal), days);
    put(paid_table(d, paid.width.into(), pal), paid);
    put(models_table(d, activity, models.width.into(), pal), models);
    let (replaced, prompts) = match tips_area {
        // Without tips the prompts take their rows too.
        Some(area) => {
            let tips = tips(area);
            let prompts = if tips.is_empty() { below } else { prompts };
            put(tips, area);
            (false, prompts)
        }
        None => {
            let tips = tips(below);
            let shown = !tips.is_empty();
            put(tips, below);
            (shown, below)
        }
    };
    if !replaced {
        let text = prompts_or_note(loaded, d, prompts.width.into(), prompts.height.into(), pal);
        put(text, prompts);
    }
}

/// The rows of the prompts and, under them, of the tips. A small panel has no
/// rows for both, and a tip then takes the place of the prompts.
fn prompts_and_tips(below: Rect) -> (Rect, Option<Rect>) {
    let least = PROMPTS_ROWS as u16;
    if below.height < least + 1 + TIPS_ROWS {
        return (below, None);
    }
    let [prompts, _, tips] = Layout::vertical([
        Constraint::Length((below.height / 3).max(least)),
        Constraint::Length(1),
        Constraint::Min(TIPS_ROWS),
    ])
    .areas(below);
    (prompts, Some(tips))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::Theme;

    const NOON: i64 = 1_797_940_800;
    const MINUTE: i64 = 60;
    const DAY: i64 = 24 * 60 * MINUTE;

    fn uses(times: &[i64]) -> Vec<Use> {
        times
            .iter()
            .map(|at| Use {
                at: *at,
                cost_usd: 1.0,
                prompt_tokens: 1_000,
            })
            .collect()
    }

    fn details(uses: Vec<Use>) -> SessionDetails {
        let event = crate::UsageEvent {
            timestamp: NOON,
            model: "claude-opus-5".into(),
            repo: "o/r".into(),
            branch: "main".into(),
            cost_usd: 4.0,
            output_tokens: 100,
            cache_read_tokens: 9_000,
            cache_creation_tokens: 1_000,
            ..Default::default()
        };
        let mut d = SessionDetails::of(&[event]).unwrap();
        d.uses = uses;
        d
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(Line::to_string).collect()
    }

    #[test]
    fn a_long_pause_takes_as_little_room_as_a_short_one() {
        let time = Timeline::new(&uses(&[NOON, NOON + IDLE, NOON + DAY, NOON + DAY + IDLE]));

        let columns = [0, IDLE, DAY / 2, DAY, DAY + IDLE].map(|t| time.column(NOON + t, 30));

        assert_eq!(columns, [0, 10, 10, 20, 29]);
        assert_eq!(Timeline::new(&[]).column(NOON, 30), 0);
        assert_eq!(Timeline::new(&uses(&[NOON])).column(NOON, 30), 0);
    }

    #[test]
    fn a_column_shows_its_largest_context_and_an_empty_one_the_last() {
        let time = Timeline::new(&uses(&[NOON, NOON + 300, NOON + 600]));
        let points = [(NOON, 5), (NOON + 10, 9), (NOON + 300, 7), (NOON + 600, 2)];

        assert_eq!(levels(&points, &time, 4), [9, 9, 7, 2]);
        assert_eq!(levels(&[], &time, 4), [0; 4]);
    }

    #[test]
    fn an_arrow_stands_over_the_drop_of_each_compaction() {
        // Arrange
        let times: Vec<i64> = (0..20).map(|i| NOON + i * MINUTE).collect();
        let d = details(uses(&times));
        let size = |i: i64| if i < 10 { 180_000 } else { 20_000 };
        let points: Vec<_> = (0..).zip(&times).map(|(i, t)| (*t, size(i))).collect();
        let area = Rect::new(0, 0, 80, CHART_FRAME + 5);

        for (theme, dots, full) in [
            (Theme::Mono, false, '\u{2588}'),
            (Theme::Dark, true, '\u{28ff}'),
        ] {
            // Act
            let pal = theme.palette(Default::default());
            let chart = context_chart(&d, &points, &[times[10] - 5], area, dots, &pal);
            let chart = text(&chart);

            // Assert
            assert_eq!(chart.len(), usize::from(area.height));
            assert!(chart[0].ends_with("\u{25bc} 1 compaction"), "{chart:#?}");
            let columns = |row: &str| row.chars().collect::<Vec<_>>();
            let arrow = columns(&chart[1]).iter().position(|c| *c == '\u{25bc}');
            let (arrow, middle) = (arrow.unwrap(), columns(&chart[4]));
            assert_eq!(middle[arrow - 1], full, "{chart:#?}");
            assert_ne!(middle[arrow], full, "{chart:#?}");
            assert!(chart.last().unwrap().contains(":00"), "{chart:#?}");
            assert!(chart.iter().all(|l| l.chars().count() <= 80), "{chart:#?}");
        }
    }

    #[test]
    fn a_column_takes_the_colour_of_its_share_of_the_scale() {
        // Arrange
        let time = Timeline::new(&uses(&[NOON, NOON + 300, NOON + 600]));
        let points = [(NOON, 20_000), (NOON + 300, 190_000)];
        let pal = Theme::Dark.palette(crate::tui::theme::ColorDepth::True);
        let colours = [10.0, 95.0].map(|pct| Some(pal.color(pal.usage_ink(pct))));

        for draw in [dot_rows, solid_rows] {
            // Act
            let rows = draw(&points, &time, 10, 4, scale_of(190_000), &pal);

            // Assert
            let bottom = rows.last().unwrap();
            assert_eq!([bottom[0].style.fg, bottom[9].style.fg], colours);
        }
        assert_ne!(colours[0], colours[1]);
        assert_eq!(
            [1, 200_000, 200_001, 9_000_000].map(scale_of),
            [200_000, 200_000, 500_000, 9_000_000]
        );
    }

    #[test]
    fn a_tick_is_short_enough_for_the_axis() {
        let ticks = [0, 22_222, 100_000, 133_333, 1_000_000].map(tick);

        assert_eq!(ticks, ["0", "22K", "100K", "133K", "1M"]);
        assert!(ticks.iter().all(|t| t.len() < usize::from(AXIS)));
    }

    #[test]
    fn the_heading_counts_one_as_one() {
        let pal = Theme::Mono.palette(Default::default());
        let activity = Activity {
            prompts: vec![crate::tui::session_details::Prompt {
                at: NOON,
                text: "go".into(),
            }],
            tools: vec![("Bash".into(), 2)],
            ..Activity::default()
        };

        let head = text(&heading(
            &details(uses(&[NOON])),
            Some(&activity),
            NOON,
            120,
            &pal,
        ));

        assert!(head[0].starts_with("o/r  main"), "{head:?}");
        for part in ["$4.00 a prompt", "1 prompt ", "1 message ", "2 tool calls"] {
            assert!(head[2].contains(part), "{part}: {head:?}");
        }
        assert!(head.iter().all(|l| l.chars().count() <= 120), "{head:?}");
    }

    #[test]
    fn the_gauges_show_only_what_the_transcript_knows() {
        let d = details(uses(&[NOON]));
        let pal = Theme::Mono.palette(Default::default());
        let points = [(NOON, 80_000), (NOON + 1, 40_000)];
        let mut activity = Activity {
            tools: vec![("Bash".into(), 10)],
            failed: Some(1),
            ..Activity::default()
        };
        let named = |a: Option<&Activity>| -> Vec<(&str, String)> {
            let all = gauges(&d, &points, a, &pal);
            all.into_iter().map(|g| (g.name, g.figure)).collect()
        };

        let known = named(Some(&activity));
        activity.failed = None;

        assert_eq!(known[0], ("Context now", compact(40_000)));
        assert_eq!(known[1], ("Cache hit", percent(0.9)));
        assert_eq!(known[2].0, "Spent on answers");
        assert_eq!(known[3], ("Tools that worked", percent(0.9)));
        assert_eq!(named(Some(&activity)).len(), 3);
        assert_eq!(named(None).len(), 3);
    }

    #[test]
    fn a_bar_fills_up_to_its_share_and_a_small_share_still_shows() {
        let pal = Theme::Mono.palette(Default::default());
        let bar = |share: f64| {
            let gauge = Gauge {
                name: "Cache hit",
                figure: "1%".into(),
                note: "of the prompt tokens".into(),
                share,
                ink: Box::new(|_| Ink::Rgb(Rgb(1, 2, 3))),
            };
            let lines = text(&gauge.lines(20, &pal));
            assert!(lines.iter().all(|l| l.chars().count() <= 20), "{lines:?}");
            (
                lines[1].matches(HALF).count(),
                lines[1].matches(LOW).count(),
            )
        };

        assert_eq!(
            [bar(0.0), bar(0.001), bar(0.5)],
            [(0, 20), (1, 19), (10, 10)]
        );
        assert_eq!([bar(1.0), bar(7.0)], [(20, 0); 2]);
    }

    #[test]
    fn a_blend_runs_from_the_first_colour_to_the_second() {
        let (from, to) = (Ink::Rgb(Rgb(0, 100, 200)), Ink::Rgb(Rgb(100, 0, 200)));

        assert!(matches!(blend(from, to, 0.0), Ink::Rgb(Rgb(0, 100, 200))));
        assert!(matches!(blend(from, to, 0.5), Ink::Rgb(Rgb(50, 50, 200))));
        assert!(matches!(blend(from, to, 1.0), Ink::Rgb(Rgb(100, 0, 200))));
    }

    #[test]
    fn the_cost_runs_by_hour_in_one_day_and_by_day_over_more() {
        // Arrange
        let pal = Theme::Mono.palette(Default::default());
        let table = |times: &[i64]| text(&when_table(&details(uses(times)), 40, &pal));

        // Act
        let hours = table(&[NOON, NOON + 1, NOON + 60 * MINUTE]);
        let days: Vec<i64> = (0..10).map(|i| NOON + i * DAY).collect();
        let days = table(&days);

        // Assert
        assert_eq!((hours.len(), hours[0].as_str()), (3, "Cost by hour"));
        assert!(
            hours[1].contains(":00") && hours[1].contains("$2.00"),
            "{hours:#?}"
        );
        assert_eq!(
            (days.len(), days[0].as_str()),
            (TABLE_ROWS.into(), "Cost by day")
        );
        assert!(
            days[1].contains("4 earlier") && days[1].contains("$4.00"),
            "{days:#?}"
        );
        assert!(days.iter().all(|l| l.chars().count() <= 40), "{days:#?}");
    }

    #[test]
    fn the_tables_keep_their_room_and_name_the_long_breaks() {
        // Arrange
        let pal = Theme::Mono.palette(Default::default());
        let mut d = details(uses(&[NOON]));
        d.breaks = crate::tui::session_details::Breaks {
            count: 2,
            cost_usd: 1.0,
        };
        d.unpriced = 1;
        d.models = vec![d.models[0].clone(); 9];
        d.agents = (0..9).map(|i| (format!("agent-{i}"), 9 - i)).collect();
        let activity = Activity {
            tools: d.agents.clone(),
            ..Activity::default()
        };

        // Act
        let paid = text(&paid_table(&d, 36, &pal));
        let models = text(&models_table(&d, Some(&activity), 36, &pal));

        // Assert
        for table in [&paid, &models] {
            assert!(table.len() <= TABLE_ROWS.into(), "{table:#?}");
            assert!(table.iter().all(|l| l.chars().count() <= 36), "{table:#?}");
        }
        assert!(paid.join("\n").contains("2 long breaks lost the cache"));
        assert!(
            paid.join("\n").contains("$1.00 to rebuild, 25%"),
            "{paid:#?}"
        );
        assert!(models.iter().any(|l| l.starts_with("tools")), "{models:#?}");
    }

    #[test]
    fn a_tall_panel_shows_the_tips_and_the_prompts_and_a_short_one_a_tip() {
        const NOW: i64 = 1_788_400_000;
        let message = crate::UsageEvent {
            timestamp: NOW,
            session_id: "one".into(),
            model: "claude-opus-5".into(),
            cost_usd: 1.0,
            ..crate::UsageEvent::default()
        };
        let mut d = SessionDetails::of(&[message]).unwrap();
        let tip = |title: &str| crate::insights::Tip {
            title: title.into(),
            text: "because".into(),
            usd: 1.0,
            saves: true,
        };
        d.insights = Some(crate::insights::Insights {
            at: NOW,
            by: "Haiku".into(),
            tips: vec![tip("first tip"), tip("second tip")],
        });
        let activity = Ok(Activity {
            prompts: vec![crate::tui::session_details::Prompt {
                at: NOW,
                text: "fix it".into(),
            }],
            ..Activity::default()
        });
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());
        let screen = |d: &SessionDetails, height| {
            let backend = aekit::tui::ratatui::backend::TestBackend::new(110, height);
            let mut terminal = aekit::tui::ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| render(f, f.area(), d, Some(&activity), NOW, true, &pal))
                .unwrap();
            format!("{}", terminal.backend())
        };

        let (tall, short) = (screen(&d, 50), screen(&d, MIN_HEIGHT));

        assert!(
            tall.contains("second tip") && tall.contains("fix it"),
            "{tall}"
        );
        assert!(
            short.contains("first tip") && !short.contains("fix it"),
            "{short}"
        );
        assert!(short.contains("Context now") && short.contains("What you paid for"));

        // Selecting a session without tips moves nothing.
        d.insights = None;
        let row = |text: &str, part: &str| text.lines().position(|l| l.contains(part));
        for (height, with_tips) in [(50, tall), (MIN_HEIGHT, short)] {
            let without = screen(&d, height);
            for part in ["Context now", "What you paid for", "Costliest prompts"] {
                let before = row(&with_tips, part);
                assert!(before.is_none() || before == row(&without, part), "{part}");
            }
            assert!(without.contains("fix it"), "{without}");
        }
    }
}
