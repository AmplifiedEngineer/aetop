// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The limits on screen. Each of the most pressing ones has a box: the percent
//! used, a meter with a pace mark and where the current pace ends. The mark
//! sits where the elapsed share of the period puts you by now, so a meter that
//! runs past it is ahead of pace.
//!
//! The details panel has two lines for every limit: a row with its name, a one
//! letter source glyph, the bar, the amount, a verdict and the time left, then
//! the figures that need a table: what is left, what is allowed and averaged
//! per hour and per day, the projected total, the lead over the pace, the full
//! reset time and where the numbers come from. The notes on the sources and
//! the burn of the period against the previous one follow.
//!
//! The source glyph: `c` is cached, read from the usage numbers Claude Code
//! keeps in its config file (past six hours this machine's messages since the
//! read are added). `r` is reported by the agent itself. `u` is a manual
//! `usage.budget.*` config value. `h` is local history, estimated from the
//! session transcripts.

use super::data::{Data, LimitsView};
use super::fmt::{fit, money, WEEKDAYS};
use super::icon::{Cue, Icon};
use super::panels::{METER, METER_THIN};
use super::projection::Reach;
use super::theme::{Ink, Palette, PaletteExt};
use crate::aggregate::date_key;
use crate::limits::{Limit, LimitPeriod, Origin, State, Unit};
use crate::limits_source::STALE_SECONDS;
use crate::period::{elapsed_text, Change};
use crate::query::{clock, day_of, weekday};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};

/// The width of the name column, so the bars of all rows start together.
const NAME_WIDTH: usize = 8;
/// The name column, the glyph and the two spaces around the glyph.
const HEAD_WIDTH: usize = NAME_WIDTH + 3;
/// The bar never shrinks below this while any other part can be dropped.
const BAR_FLOOR: usize = 10;
/// The bar stops growing here, so a wide screen is not one long bar.
const BAR_MAX: usize = 60;
/// The width of each bar of the spend comparison.
const MINI_BAR: usize = 10;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_DAY: i64 = 86_400;
/// From this many days left the countdown drops the hours.
const DAYS_ONLY_FROM: i64 = 2;
/// The share of a full bar, in percent, that the marker position is scaled to.
const PERCENT: f64 = 100.0;

/// The separator between the pieces of a line.
const GAP: usize = 2;
/// The separator between a piece and the one it belongs to.
const TIGHT: usize = 1;

// How the pieces of a row drop out on a narrow screen. The highest rank goes
// first, `0` never goes.
const KEEP: u8 = 0;
const STALE_RANK: u8 = 1;
const AMOUNT_RANK: u8 = 5;
const COUNTDOWN_RANK: u8 = 4;
const CLAUSE_RANK: u8 = 3;
const DATE_RANK: u8 = 6;

// The pieces of the figures line, in the order they drop. The source stays
// until the least useful figures are gone, because a stale or partial source
// changes what the numbers mean.
const LEFT_RANK: u8 = KEEP;
const SOURCE_RANK: u8 = 1;
const PACE_RANK: u8 = 2;
const ALLOW_RANK: u8 = 3;
const PROJECTED_RANK: u8 = 4;
const RESETS_RANK: u8 = 5;
const AVERAGE_RANK: u8 = 6;

// The width of each figure, so two figure lines line up.
const LEFT_COLUMN: usize = 12;
const PACE_COLUMN: usize = 11;
const ALLOW_COLUMN: usize = 22;
const PROJECTED_COLUMN: usize = 12;
const AVERAGE_COLUMN: usize = 21;
const RESETS_COLUMN: usize = 26;

// The spend line.
const CHANGE_RANK: u8 = 1;
const PREVIOUS_RANK: u8 = 2;
const BARS_RANK: u8 = 3;
const SPEND_AVERAGE_RANK: u8 = 4;

/// A lead over the pace past this many points is drawn in the warning color.
const AHEAD_WARN_POINTS: f64 = 10.0;

const GLYPH_CACHED: &str = "c";
const GLYPH_REPORTED: &str = "r";
const GLYPH_MANUAL: &str = "u";
const GLYPH_HISTORY: &str = "h";

/// The pace mark of a box meter.
const METER_MARKER: &str = "\u{2503}";
const ASCII_FILLED: &str = "#";
const ASCII_EMPTY: &str = "-";
const ASCII_MARKER: &str = "|";

/// The verdict words. The mark before each comes from `Icon`.
const WORD_REACHED: &str = "reached";
const WORD_HITS: &str = "hits it";
const WORD_CLOSE: &str = "close";
const WORD_OK: &str = "ok";
const WORD_EARLY: &str = "too early";

fn fg(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

/// `10-12 09:30` for a second, in the chosen time zone.
pub(super) fn stamp(at: i64) -> String {
    let date = date_key(day_of(at));
    format!("{} {}", &date[5..], &clock(at)[..5])
}

/// `Fri 10-12 09:30` for a second, in the chosen time zone.
fn weekday_stamp(at: i64) -> String {
    format!("{} {}", WEEKDAYS[weekday(day_of(at))], stamp(at))
}

/// A dollar figure without cents from one hundred up, where cents are noise.
fn dollars(n: f64) -> String {
    if n.abs() >= 100.0 {
        let whole = money(n.round());
        whole.trim_end_matches(".00").to_string()
    } else {
        money(n)
    }
}

fn amount(unit: Unit, n: f64) -> String {
    match unit {
        Unit::Dollars => dollars(n),
        Unit::Percent => format!("{n:.0}%"),
    }
}

fn rate(unit: Unit, n: Option<f64>) -> String {
    match (unit, n) {
        (_, None) => "n/a".to_string(),
        (Unit::Dollars, Some(n)) => dollars(n),
        (Unit::Percent, Some(n)) => format!("{n:.1}%"),
    }
}

pub(super) fn name(l: &Limit) -> &'static str {
    match (l.period, l.unit) {
        (LimitPeriod::FiveHour, _) => "5 hour window",
        (LimitPeriod::SevenDay, _) => "weekly window",
        (LimitPeriod::Daily, _) => "daily budget",
        (LimitPeriod::Weekly, Unit::Percent) => "weekly spend limit",
        (LimitPeriod::Monthly, Unit::Percent) => "monthly spend limit",
        (LimitPeriod::Weekly, _) => "weekly budget",
        (LimitPeriod::Monthly, _) => "monthly budget",
    }
}

/// The name that fits the name column. The unit tells a weekly window from a
/// weekly budget: a window is a percent, a budget is dollars.
fn short_name(l: &Limit) -> &'static str {
    match l.period {
        LimitPeriod::FiveHour => "5 hour",
        LimitPeriod::SevenDay => "7 day",
        LimitPeriod::Daily => "Daily",
        LimitPeriod::Weekly => "Weekly",
        LimitPeriod::Monthly => "Monthly",
    }
}

fn origin_glyph(origin: Origin) -> &'static str {
    match origin {
        Origin::Cached => GLYPH_CACHED,
        Origin::Manual => GLYPH_MANUAL,
        Origin::Reported(_) => GLYPH_REPORTED,
    }
}

/// The time left as a number the eye can scan: days from two days out, then
/// hours and minutes.
fn countdown(seconds: i64) -> String {
    let s = seconds.max(0);
    if s / SECONDS_PER_DAY >= DAYS_ONLY_FROM {
        format!("{}d", s / SECONDS_PER_DAY)
    } else {
        elapsed_text(s)
    }
}

/// Where the reset falls, short: the clock inside a day, else weekday and date.
fn reset_hint(end: i64, now: i64) -> String {
    if end - now < SECONDS_PER_DAY {
        clock(end)[..5].to_string()
    } else {
        let date = date_key(day_of(end));
        format!("{} {}", WEEKDAYS[weekday(day_of(end))], &date[5..])
    }
}

/// The share of the period that has passed, from 0 to 1.
fn elapsed_share(l: &Limit, now: i64) -> f64 {
    let span = l.end - l.start;
    if span <= 0 {
        return 0.0;
    }
    ((now - l.start) as f64 / span as f64).clamp(0.0, 1.0)
}

/// The share of the limit used, in percent, from 0 to 100.
fn used_percent(l: &Limit) -> f64 {
    if l.limit > 0.0 {
        (l.used / l.limit * PERCENT).clamp(0.0, PERCENT)
    } else {
        0.0
    }
}

/// The cell of a `width` cell bar the pace marker sits in.
fn marker_cell(share: f64, width: usize) -> usize {
    let cell = (share.clamp(0.0, 1.0) * width as f64) as usize;
    cell.min(width.saturating_sub(1))
}

/// A bar with no marker, `filled` of `width` cells, for the spend comparison.
fn plain_bar(pal: &Palette, icon: Icon, fraction: f64, width: usize) -> Vec<Span<'static>> {
    let (filled_glyph, empty_glyph, _) = meter_glyphs(pal, icon);
    let filled = ((fraction.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    vec![
        Span::styled(filled_glyph.repeat(filled), fg(pal, pal.fg)),
        Span::styled(empty_glyph.repeat(width - filled), fg(pal, pal.track)),
    ]
}

/// A piece of a line. When the line is too wide, the pieces with the highest
/// `drop` go first. `0` is never dropped.
struct Seg {
    drop: u8,
    /// Joined to the piece before it by one space, not two.
    tight: bool,
    spans: Vec<Span<'static>>,
}

impl Seg {
    fn new(drop: u8, spans: Vec<Span<'static>>) -> Seg {
        Seg {
            drop,
            tight: false,
            spans,
        }
    }

    fn text(drop: u8, text: String, style: Style) -> Seg {
        Seg::new(drop, vec![Span::styled(text, style)])
    }

    fn tight(mut self) -> Seg {
        self.tight = true;
        self
    }

    fn width(&self) -> usize {
        self.spans.iter().map(|s| s.content.chars().count()).sum()
    }

    fn gap(&self) -> usize {
        if self.tight {
            TIGHT
        } else {
            GAP
        }
    }
}

fn total(segs: &[Seg]) -> usize {
    segs.iter()
        .enumerate()
        .map(|(i, s)| s.width() + if i > 0 { s.gap() } else { 0 })
        .sum()
}

/// The pieces that fit `width`: the highest-ranked are removed until the
/// rest fit, the last of a rank first.
fn keep(mut segs: Vec<Seg>, width: usize) -> Vec<Seg> {
    while total(&segs) > width {
        let Some(worst) = segs.iter().map(|s| s.drop).max().filter(|d| *d > 0) else {
            break;
        };
        if let Some(i) = segs.iter().rposition(|s| s.drop == worst) {
            segs.remove(i);
        }
    }
    segs
}

/// The spans of the pieces, with their separators.
fn spans_of(segs: Vec<Seg>) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (i, seg) in segs.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" ".repeat(seg.gap())));
        }
        spans.extend(seg.spans);
    }
    spans
}

/// The spans of the pieces that fit `width`.
fn keep_spans(segs: Vec<Seg>, width: usize) -> Vec<Span<'static>> {
    spans_of(keep(segs, width))
}

/// The verdict of a limit: a mark and a word, colored by state.
fn verdict(pal: &Palette, icon: Icon, l: &Limit, now: i64) -> (Seg, Option<State>) {
    let Some(h) = l.headroom(now) else {
        return (
            Seg::text(KEEP, "no limit".into(), fg(pal, pal.inactive)),
            None,
        );
    };
    let (cue, word, ink) = match h.state {
        State::Exceeded => (Cue::Alert, WORD_REACHED, pal.error),
        State::WillExceed { .. } => (Cue::Alert, WORD_HITS, pal.error),
        State::OnTrack => (Cue::Watch, WORD_CLOSE, pal.warn),
        State::Under => (Cue::Fine, WORD_OK, pal.live),
        State::Unknown => (Cue::Unknown, WORD_EARLY, pal.inactive),
    };
    let weight = if cue == Cue::Alert {
        Modifier::BOLD
    } else {
        Modifier::empty()
    };
    let text = format!("{}{word}", icon.mark(cue));
    (
        Seg::text(KEEP, text, fg(pal, ink).add_modifier(weight)),
        Some(h.state),
    )
}

/// The clause after the verdict: when the limit is reached, or that it is
/// safe. A limit that will be hit already says so in the verdict word, so
/// its clause is only the time.
fn clause(pal: &Palette, l: &Limit, now: i64, v: &LimitsView, state: Option<State>) -> Option<Seg> {
    let reach = super::projection::reach(l, v.recent_cost_24h, now)?;
    let will_hit = matches!(state, Some(State::WillExceed { .. }));
    let dim = fg(pal, pal.fg);
    match reach {
        Reach::In { seconds, recent } => {
            let pace = if recent { " (24h)" } else { "" };
            let text = if will_hit {
                format!("in {}{pace}", elapsed_text(seconds))
            } else {
                format!("hits it in {}{pace}", elapsed_text(seconds))
            };
            let seg = Seg::text(CLAUSE_RANK, text, fg(pal, pal.error));
            Some(if will_hit { seg.tight() } else { seg })
        }
        Reach::Safe => Some(Seg::text(CLAUSE_RANK, "safe".to_string(), dim)),
    }
}

/// How stale the reading behind a limit is, when it is. Shown on the row,
/// because a stale number can mislead.
fn stale_text(l: &Limit, v: &LimitsView) -> Option<String> {
    match (l.origin, v.cache_age) {
        (Origin::Cached, Some(a)) if a > STALE_SECONDS => {
            Some(format!("stale {}", elapsed_text(a)))
        }
        _ => None,
    }
}

/// The source label of a limit: where it came from, and how old when that
/// matters.
fn tag(origin: Origin, cache_age: Option<i64>, plus_local: bool, all_machines: bool) -> String {
    match origin {
        // A manual budget is counted from this machine's transcripts, plus the
        // synced events of other machines when there are any.
        Origin::Reported(source) => source.to_string(),
        Origin::Manual if all_machines => "manual, all machines".to_string(),
        Origin::Manual => "manual, local".to_string(),
        Origin::Cached => match cache_age {
            // Past the freshness limit the cache's used amount is the floor
            // and this machine's messages since the read are added; other
            // machines and the web apps since then are missed.
            Some(a) if a > STALE_SECONDS && plus_local => {
                format!("cached {} ago, plus this machine since", elapsed_text(a))
            }
            // No usable amount in the cache: the bar is this machine alone,
            // which misses other machines and the web apps.
            Some(a) if a > STALE_SECONDS => {
                format!(
                    "limit cached {} ago, used is this machine only",
                    elapsed_text(a)
                )
            }
            Some(a) if a < SECONDS_PER_MINUTE => "cached just now".to_string(),
            Some(a) => format!("cached {} ago", elapsed_text(a)),
            None => "cached".to_string(),
        },
    }
}

/// The right part of a limit's row, the pieces that fit beside a bar of at
/// least `BAR_FLOOR` cells.
fn limit_tail(
    pal: &Palette,
    icon: Icon,
    l: &Limit,
    now: i64,
    v: &LimitsView,
    width: usize,
) -> Vec<Seg> {
    let pct = used_percent(l);
    let plain = fg(pal, pal.fg);
    let (verdict_seg, state) = verdict(pal, icon, l, now);
    let mut tail = vec![Seg::text(
        KEEP,
        format!("{pct:>3.0}%"),
        fg(pal, pal.usage_text_ink(pct)).add_modifier(Modifier::BOLD),
    )];
    // A percent limit says its amount in the percent already.
    if l.unit == Unit::Dollars {
        tail.push(Seg::text(
            AMOUNT_RANK,
            format!("{} of {}", amount(l.unit, l.used), amount(l.unit, l.limit)),
            plain,
        ));
    }
    tail.push(verdict_seg);
    tail.extend(clause(pal, l, now, v, state));
    tail.extend(stale_text(l, v).map(|t| Seg::text(STALE_RANK, t, fg(pal, pal.warn))));
    tail.push(Seg::text(
        COUNTDOWN_RANK,
        format!("resets in {}", countdown(l.end - now)),
        plain,
    ));
    tail.push(
        Seg::text(
            DATE_RANK,
            format!("({})", reset_hint(l.end, now)),
            fg(pal, pal.inactive),
        )
        .tight(),
    );
    let room = width.saturating_sub(HEAD_WIDTH + GAP);
    keep(tail, room.saturating_sub(BAR_FLOOR))
}

/// The one row of a limit: name, source glyph, bar with the pace marker,
/// percent, amount, verdict and time left. `tail_width` is the widest tail of
/// the rows drawn together, so their bars start and end in the same cells.
fn limit_line(
    pal: &Palette,
    icon: Icon,
    l: &Limit,
    now: i64,
    v: &LimitsView,
    width: usize,
    tail_width: usize,
) -> Line<'static> {
    let mut spans = vec![
        Span::styled(
            format!("{:<NAME_WIDTH$}", short_name(l)),
            fg(pal, pal.title).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(origin_glyph(l.origin), fg(pal, pal.inactive)),
        Span::raw(" "),
    ];
    let tail = limit_tail(pal, icon, l, now, v, width);
    let own = total(&tail);
    let room = width.saturating_sub(HEAD_WIDTH + GAP);
    let bar_width = room.saturating_sub(tail_width.max(own)).clamp(1, BAR_MAX);
    spans.extend(meter_spans(
        pal,
        icon,
        used_percent(l),
        elapsed_share(l, now),
        bar_width,
    ));
    spans.push(Span::raw(" ".repeat(GAP)));
    spans.extend(spans_of(tail));
    Line::from(spans)
}

/// How far the used share is ahead of (positive) or behind the elapsed
/// share, in points of the limit.
fn pace_points(l: &Limit, now: i64) -> f64 {
    used_percent(l) - elapsed_share(l, now) * PERCENT
}

fn column(text: String, width: usize) -> String {
    format!("{text:<width$}")
}

/// The dim line under a limit: the figures that need a table, in columns, and
/// where the numbers come from.
fn figures_line(pal: &Palette, l: &Limit, now: i64, v: &LimitsView, width: usize) -> Line<'static> {
    let dim = fg(pal, pal.inactive);
    let plain = fg(pal, pal.fg);
    let source = tag(l.origin, v.cache_age, v.cached_plus_local, v.all_machines);
    let mut segs = Vec::new();
    if let Some(h) = l.headroom(now) {
        segs.push(Seg::text(
            LEFT_RANK,
            column(format!("left {}", amount(l.unit, h.remaining)), LEFT_COLUMN),
            plain,
        ));
        let points = pace_points(l, now);
        let pace_ink = if points > AHEAD_WARN_POINTS {
            pal.warn
        } else {
            pal.live
        };
        segs.push(Seg::text(
            PACE_RANK,
            column(format!("pace {points:+.0}pt"), PACE_COLUMN),
            fg(pal, pace_ink),
        ));
        segs.push(Seg::text(
            ALLOW_RANK,
            column(
                format!(
                    "allow {}/h {}/d",
                    rate(l.unit, h.allowed_per_hour),
                    rate(l.unit, h.allowed_per_day)
                ),
                ALLOW_COLUMN,
            ),
            plain,
        ));
        segs.push(Seg::text(
            PROJECTED_RANK,
            column(
                format!("proj {}", rate(l.unit, h.projected)),
                PROJECTED_COLUMN,
            ),
            plain,
        ));
        segs.push(Seg::text(
            AVERAGE_RANK,
            column(
                format!(
                    "avg {}/h {}/d",
                    rate(l.unit, h.avg_per_hour),
                    rate(l.unit, h.avg_per_day)
                ),
                AVERAGE_COLUMN,
            ),
            plain,
        ));
    }
    segs.push(Seg::text(
        RESETS_RANK,
        column(
            format!("resets {} {}", weekday_stamp(l.end), crate::tz::label()),
            RESETS_COLUMN,
        ),
        plain,
    ));
    segs.push(Seg::text(SOURCE_RANK, source, dim));
    let head = format!("{:<HEAD_WIDTH$}", short_name(l));
    let rest = width.saturating_sub(HEAD_WIDTH);
    let mut spans = vec![Span::styled(head, dim)];
    spans.extend(spans_of(keep(segs, rest)));
    Line::from(spans)
}

/// A note about where the numbers come from.
struct Note {
    text: String,
    ink: Ink,
}

/// What Claude Code reported as used, with its age, when no bar above shows
/// that figure: a bar from a manual budget or a stale cache counts only this
/// machine. A fresh cache replaces the estimate, so it needs no note.
fn reported_note(v: &LimitsView, now: i64) -> Option<String> {
    let (read_at, used) = v.reported?;
    let monthly = v
        .limits
        .iter()
        .find(|l| l.period == LimitPeriod::Monthly && l.unit == Unit::Dollars)?;
    let age = (now - read_at).max(0);
    let stale = age > STALE_SECONDS;
    // The bar of a fresh cache already shows the newest figure, whichever
    // source the reported one came from.
    let fresh_cache = v.cache_age.is_some_and(|a| a <= STALE_SECONDS);
    if monthly.origin == Origin::Cached && fresh_cache {
        return None;
    }
    let suffix = if stale { " (stale)" } else { "" };
    Some(format!(
        "Claude reported {} used this month, read {} ago{suffix}; run /usage in Claude Code to refresh it",
        crate::limits_source::amount(Unit::Dollars, used),
        elapsed_text(age),
    ))
}

/// Says that a manual monthly budget is set and the detected one applies.
fn both_budgets_line(v: &LimitsView) -> Option<String> {
    let (manual, detected) = v.manual_beside_detected?;
    Some(format!(
        "Manual monthly budget {} and detected {}: the detected one applies",
        money(manual),
        money(detected)
    ))
}

fn notes(pal: &Palette, v: &LimitsView, now: i64) -> Vec<Note> {
    let note = |text: String, ink: Ink| Note { text, ink };
    [
        both_budgets_line(v).map(|t| note(t, pal.warn)),
        reported_note(v, now).map(|t| note(t, pal.fg)),
        v.windows_note.map(|t| note(t.to_string(), pal.inactive)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The change of the spend against the previous period, as a signed percent.
fn change_text(now: f64, before: f64) -> String {
    match Change::of(now, before).percent {
        Some(p) => format!("{p:+.0}%"),
        None => "new".to_string(),
    }
}

/// The spend line: this period against the previous one as two bars on the
/// same scale, the change, and the average rate.
fn burn_line(pal: &Palette, icon: Icon, v: &LimitsView, width: usize) -> Line<'static> {
    let plain = fg(pal, pal.fg);
    let scale = v.burn.cost_usd.max(v.previous.cost_usd);
    let fraction = |n: f64| if scale > 0.0 { n / scale } else { 0.0 };
    let (now_cost, before) = (v.burn.cost_usd, v.previous.cost_usd);
    let change_ink = if now_cost > before {
        pal.warn
    } else {
        pal.live
    };
    let average = match (v.burn.per_hour, v.burn.per_day) {
        (Some(h), Some(d)) => format!("avg {}/h {}/d", money(h), money(d)),
        _ => "avg n/a".to_string(),
    };
    let head = vec![
        Span::styled(
            format!("{:<NAME_WIDTH$}", "Spend"),
            fg(pal, pal.title).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(GLYPH_HISTORY, fg(pal, pal.inactive)),
        Span::raw(" "),
    ];
    let segs = vec![
        Seg::text(
            KEEP,
            format!("{} {}", v.period.label(), dollars(now_cost)),
            plain,
        ),
        Seg::new(
            BARS_RANK,
            plain_bar(pal, icon, fraction(now_cost), MINI_BAR),
        )
        .tight(),
        Seg::text(
            PREVIOUS_RANK,
            format!("{} {}", v.period.previous_label(), dollars(before)),
            plain,
        ),
        Seg::new(BARS_RANK, plain_bar(pal, icon, fraction(before), MINI_BAR)).tight(),
        Seg::text(
            CHANGE_RANK,
            change_text(now_cost, before),
            fg(pal, change_ink),
        ),
        Seg::text(SPEND_AVERAGE_RANK, average, fg(pal, pal.inactive)),
    ];
    let mut spans = head;
    spans.extend(keep_spans(segs, width.saturating_sub(HEAD_WIDTH)));
    Line::from(spans)
}

/// The row where no limit is known: an empty bar and how to set one.
fn no_limit_line(pal: &Palette, icon: Icon, width: usize) -> Line<'static> {
    let dim = fg(pal, pal.inactive);
    let hint = "press b to set a monthly budget";
    let room = width.saturating_sub(HEAD_WIDTH + GAP + hint.chars().count());
    let bar = room.clamp(BAR_FLOOR.min(width), BAR_MAX);
    let (_, empty, _) = meter_glyphs(pal, icon);
    Line::from(vec![
        Span::styled(
            format!("{:<NAME_WIDTH$}", "No limit"),
            dim.add_modifier(Modifier::BOLD),
        ),
        Span::raw("   "),
        Span::styled(empty.repeat(bar), fg(pal, pal.track)),
        Span::raw(" ".repeat(GAP)),
        Span::styled(fit(hint, width.saturating_sub(HEAD_WIDTH + bar + GAP)), dim),
    ])
}

/// The lines of the details panel for a column `width` wide.
pub fn lines(data: &Data, pal: &Palette, icon: Icon, width: usize) -> Vec<Line<'static>> {
    let v = &data.limits;
    let mut lines: Vec<Line<'static>> = Vec::new();
    if v.limits.is_empty() {
        lines.push(no_limit_line(pal, icon, width));
    }
    let tail_width = v
        .limits
        .iter()
        .map(|l| total(&limit_tail(pal, icon, l, data.now, v, width)))
        .max()
        .unwrap_or(0);
    for l in &v.limits {
        lines.push(limit_line(pal, icon, l, data.now, v, width, tail_width));
        lines.push(figures_line(pal, l, data.now, v, width));
    }
    for note in notes(pal, v, data.now) {
        lines.push(Line::styled(fit(&note.text, width), fg(pal, note.ink)));
    }
    lines.push(burn_line(pal, icon, v, width));
    lines
}

/// The most limits with a box of their own.
pub const MAX_BOXES: usize = 2;

/// What the boxes leave to the details panel: `+1 limit, 2 notes`, `None` when
/// they say it all.
pub fn left_out(data: &Data, pal: &Palette) -> Option<String> {
    let counted = |n: usize, what: &str| match n {
        0 => None,
        1 => Some(format!("1 {what}")),
        _ => Some(format!("{n} {what}s")),
    };
    let more = data.limits.limits.len().saturating_sub(MAX_BOXES);
    let parts: Vec<String> = [
        counted(more, "more limit"),
        counted(notes(pal, &data.limits, data.now).len(), "note"),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// The title of a limit's box.
pub fn box_title(l: &Limit) -> &'static str {
    match (l.period, l.unit) {
        (LimitPeriod::FiveHour, _) => "5 hour limit",
        (LimitPeriod::SevenDay, _) => "Weekly limit",
        (LimitPeriod::Daily, _) => "Daily budget",
        (LimitPeriod::Weekly, Unit::Percent) => "Weekly spend limit",
        (LimitPeriod::Monthly, Unit::Percent) => "Monthly spend limit",
        (LimitPeriod::Weekly, _) => "Weekly budget",
        (LimitPeriod::Monthly, _) => "Monthly budget",
    }
}

/// The longest of `forms` that fits `width`, else the last one cut to it.
fn longest(forms: &[String], width: usize) -> String {
    forms
        .iter()
        .find(|f| f.chars().count() <= width)
        .cloned()
        .unwrap_or_else(|| forms.last().map_or(String::new(), |f| fit(f, width)))
}

/// Where the current pace ends and when the limit starts again, in the color
/// of the state. A stale reading says so first, because it can mislead.
fn pace_line(pal: &Palette, l: &Limit, now: i64, v: &LimitsView, width: usize) -> Line<'static> {
    let left = elapsed_text((l.end - now).max(0));
    let resets = format!("resets in {left}");
    if let Some(stale) = stale_text(l, v) {
        let forms = [format!("{stale}, {resets}"), stale];
        return Line::styled(longest(&forms, width), fg(pal, pal.warn));
    }
    let Some(h) = l.headroom(now) else {
        return Line::styled(longest(&[resets, left], width), fg(pal, pal.inactive));
    };
    let ink = match h.state {
        State::Exceeded | State::WillExceed { .. } => pal.error,
        State::OnTrack => pal.warn,
        State::Under | State::Unknown => pal.inactive,
    };
    let end = h
        .projected
        .filter(|_| l.limit > 0.0 && h.state != State::Exceeded);
    let forms = match (h.state, end) {
        (State::Exceeded, _) => vec![format!("limit reached, {resets}"), resets],
        (_, None) => vec![format!("too early to tell, {resets}"), resets],
        (state, Some(end)) => {
            let pct = end / l.limit * PERCENT;
            let full = match state {
                State::WillExceed { at } => Some(format!(
                    "on pace for {pct:.0}%, full in {}, {resets}",
                    elapsed_text((at - now).max(0))
                )),
                _ => None,
            };
            full.into_iter()
                .chain([
                    format!("on pace for {pct:.0}%, {resets}"),
                    format!("pace {pct:.0}%, {left} left"),
                    format!("pace {pct:.0}%"),
                ])
                .collect()
        }
    };
    Line::styled(longest(&forms, width), fg(pal, ink))
}

/// The three lines of a limit's box, `width` cells wide: used and left, the
/// meter with its pace mark, and where the pace ends.
pub fn box_lines(
    data: &Data,
    pal: &Palette,
    icon: Icon,
    l: &Limit,
    width: usize,
) -> Vec<Line<'static>> {
    let (v, now) = (&data.limits, data.now);
    let pct = used_percent(l);
    let dim = fg(pal, pal.inactive);
    let used = format!("{pct:.0}%");
    let left = l.headroom(now).map_or(PERCENT - pct, |h| h.remaining);
    let (said, rest) = match l.unit {
        Unit::Dollars => (
            vec![
                format!(" used  {} of {}", dollars(l.used), dollars(l.limit)),
                format!(" of {}", dollars(l.limit)),
                String::new(),
            ],
            format!("{} left", dollars(left)),
        ),
        Unit::Percent => (
            vec![" used".to_string(), String::new()],
            format!("{left:.0}% left"),
        ),
    };
    let taken = used.chars().count() + 1 + rest.chars().count();
    let said = longest(&said, width.saturating_sub(taken));
    let gap = width.saturating_sub(taken + said.chars().count()) + 1;
    vec![
        Line::from(vec![
            Span::styled(
                used,
                fg(pal, pal.usage_text_ink(pct)).add_modifier(Modifier::BOLD),
            ),
            Span::styled(said, dim),
            Span::raw(" ".repeat(gap)),
            Span::styled(rest, dim),
        ]),
        Line::from(meter_spans(pal, icon, pct, elapsed_share(l, now), width)),
        pace_line(pal, l, now, v, width),
    ]
}

/// The filled cell of a meter, the rest, and the pace mark.
fn meter_glyphs(pal: &Palette, icon: Icon) -> (&'static str, &'static str, &'static str) {
    match icon {
        Icon::Off => (ASCII_FILLED, ASCII_EMPTY, ASCII_MARKER),
        _ if pal.mono => (METER, METER_THIN, METER_MARKER),
        _ => (METER, METER, METER_MARKER),
    }
}

/// The meter of a limit. A filled cell wears the color of its place on the
/// scale, and the pace mark is another glyph, so it reads without color.
fn meter_spans(
    pal: &Palette,
    icon: Icon,
    pct: f64,
    share: f64,
    width: usize,
) -> Vec<Span<'static>> {
    let (full, empty, mark) = meter_glyphs(pal, icon);
    let filled = ((pct / PERCENT * width as f64).round() as usize).min(width);
    let marker = marker_cell(share, width);
    (0..width)
        .map(|i| {
            if i == marker {
                Span::styled(mark, fg(pal, pal.title).add_modifier(Modifier::BOLD))
            } else if i < filled {
                let at = i as f64 / width as f64 * PERCENT;
                Span::styled(full, fg(pal, pal.usage_ink(at)))
            } else {
                Span::styled(empty, fg(pal, pal.track))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::{ColorDepth, Theme};

    const HOUR: i64 = 3600;

    #[test]
    fn a_manual_budget_names_the_machines_it_counts() {
        // (other machines synced, label)
        for (all_machines, want) in [(false, "manual, local"), (true, "manual, all machines")] {
            // Act
            let label = tag(Origin::Manual, None, false, all_machines);

            // Assert
            assert_eq!(label, want);
        }
    }

    fn limit(used: f64) -> Limit {
        Limit {
            unit: Unit::Percent,
            period: LimitPeriod::Monthly,
            origin: Origin::Manual,
            used,
            limit: 100.0,
            start: 0,
            end: 100 * HOUR,
        }
    }

    fn pal() -> Palette {
        Theme::Standard.palette(ColorDepth::True)
    }

    fn shown(icon: Icon, used: f64, now: i64) -> (String, Modifier) {
        let (seg, _) = verdict(&pal(), icon, &limit(used), now);
        let span = &seg.spans[0];
        (span.content.to_string(), span.style.add_modifier)
    }

    fn text(spans: &[Span<'_>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn both_budgets_are_named_with_the_one_that_applies() {
        let mut v = LimitsView::default();
        assert_eq!(both_budgets_line(&v), None);
        v.manual_beside_detected = Some((1000.0, 2000.0));

        assert_eq!(
            both_budgets_line(&v).as_deref(),
            Some(
                "Manual monthly budget $1,000.00 and detected $2,000.00: the detected one applies"
            )
        );
    }

    #[test]
    fn each_state_starts_with_its_own_ascii_mark_when_the_icon_is_off() {
        // Arrange
        let ten_hours = 10 * HOUR;
        let cases = [
            (100.0, ten_hours, "! reached"),
            (20.0, ten_hours, "! hits it"),
            (9.0, ten_hours, "~ close"),
            (5.0, ten_hours, "+ ok"),
            (5.0, HOUR / 2, "? too early"),
        ];

        for (used, now, want) in cases {
            // Act
            let (text, _) = shown(Icon::Off, used, now);

            // Assert
            assert_eq!(text, want);
        }
    }

    #[test]
    fn a_utf8_terminal_gets_symbols_and_only_alerts_are_bold() {
        // Arrange
        let ten_hours = 10 * HOUR;

        // Act
        let reached = shown(Icon::Wide, 100.0, ten_hours);
        let watch = shown(Icon::Wide, 9.0, ten_hours);

        // Assert
        assert_eq!(reached.0, "\u{25b2} reached");
        assert!(reached.1.contains(Modifier::BOLD));
        assert_eq!(watch.0, "\u{25c6} close");
        assert!(!watch.1.contains(Modifier::BOLD));
    }

    #[test]
    fn the_pace_marker_sits_at_the_elapsed_share_of_the_bar() {
        // (elapsed share, bar width, cell)
        for (share, width, cell) in [
            (0.0, 20, 0),
            (0.25, 20, 5),
            (0.5, 20, 10),
            (0.99, 20, 19),
            (1.0, 20, 19),
            (1.5, 20, 19),
            (-1.0, 20, 0),
            (0.5, 1, 0),
        ] {
            assert_eq!(marker_cell(share, width), cell, "{share} of {width}");
        }
    }

    #[test]
    fn the_bar_draws_one_marker_and_fills_to_the_used_share() {
        // Arrange
        let (pct, share, width) = (50.0, 0.8, 10);

        for (icon, filled, empty, marker) in [
            (Icon::Wide, METER, METER_THIN, METER_MARKER),
            (Icon::Off, "#", "-", "|"),
        ] {
            // Act
            let mono = Theme::Mono.palette(ColorDepth::True);
            let cells = meter_spans(&mono, icon, pct, share, width);

            // Assert
            let drawn: Vec<&str> = cells.iter().map(|c| c.content.as_ref()).collect();
            assert_eq!(drawn.len(), width);
            assert_eq!(drawn.iter().filter(|c| **c == marker).count(), 1);
            assert_eq!(drawn[marker_cell(share, width)], marker);
            assert_eq!(drawn.iter().filter(|c| **c == filled).count(), 5);
            assert_eq!(drawn.iter().filter(|c| **c == empty).count(), 4);
        }
    }

    #[test]
    fn a_bar_past_the_marker_is_ahead_of_pace_and_one_short_of_it_is_behind() {
        // Arrange
        let mut l = limit(80.0);
        l.start = 0;
        l.end = 100 * HOUR;
        let now = 50 * HOUR;

        // Act
        let ahead = pace_points(&l, now);
        l.used = 20.0;
        let behind = pace_points(&l, now);

        // Assert
        assert_eq!(ahead.round(), 30.0);
        assert_eq!(behind.round(), -30.0);
    }

    fn view_with(limits: Vec<Limit>) -> LimitsView {
        LimitsView {
            limits,
            ..LimitsView::default()
        }
    }

    fn row(l: &Limit, now: i64, v: &LimitsView, width: usize, tail: usize) -> String {
        text(&limit_line(&pal(), Icon::Off, l, now, v, width, tail).spans)
    }

    fn budget(used: f64) -> Limit {
        Limit {
            unit: Unit::Dollars,
            limit: 800.0,
            ..limit(used)
        }
    }

    #[test]
    fn a_row_drops_its_pieces_in_rank_order_as_the_screen_narrows() {
        // Arrange: halfway used a hundred hours in, so it will be hit.
        let l = budget(400.0);
        let now = 40 * HOUR;
        let v = view_with(vec![l.clone()]);
        // The pieces in the order they drop: the date, the amount, the
        // countdown, the time to the limit.
        let pieces = ["(", "$400 of $800", "resets in", "hits it in"];

        let mut fewest = pieces.len();
        for width in (HEAD_WIDTH + 12..=160).rev() {
            // Act
            let line = row(&l, now, &v, width, 0);

            // Assert: a piece that survives means every later one survives.
            let present: Vec<bool> = pieces.iter().map(|p| line.contains(p)).collect();
            for (i, here) in present.iter().enumerate() {
                if *here {
                    assert!(
                        present[i + 1..].iter().all(|p| *p),
                        "{width}: {present:?} {line}"
                    );
                }
            }
            fewest = fewest.min(present.iter().filter(|p| **p).count());
            assert!(line.contains("50%") && line.contains("! hits it"), "{line}");
        }
        assert_eq!(fewest, 0, "the narrowest rows drop every optional piece");
        assert!(row(&l, now, &v, 150, 0).contains("(Mon 01-05)"));
        assert!(row(&l, now, &v, 150, 0).contains("$400 of $800"));
    }

    #[test]
    fn a_row_never_overflows_and_keeps_the_percent_and_verdict() {
        let l = limit(50.0);
        let v = view_with(vec![l.clone()]);

        for width in 40..=160 {
            // Act
            let line = row(&l, 40 * HOUR, &v, width, 0);

            // Assert
            assert!(line.chars().count() <= width, "{width}: {line}");
            assert!(line.contains("50%"), "{width}: {line}");
            assert!(line.contains("hits it"), "{width}: {line}");
        }
    }

    #[test]
    fn the_bar_grows_with_the_header_width_until_its_cap() {
        let l = limit(50.0);
        let v = view_with(vec![l.clone()]);
        let bar = |w: usize| {
            row(&l, 40 * HOUR, &v, w, 0)
                .chars()
                .skip(HEAD_WIDTH)
                .take_while(|c| matches!(c, '#' | '-' | '|'))
                .count()
        };

        assert!(bar(80) < bar(120));
        assert!(bar(120) <= bar(150));
        assert_eq!(bar(400), BAR_MAX);
    }

    #[test]
    fn rows_drawn_together_share_one_bar_width() {
        let (a, b) = (budget(400.0), limit(30.0));
        let v = view_with(vec![a.clone(), b.clone()]);
        let width = 100;
        let widest = [&a, &b]
            .iter()
            .map(|l| total(&limit_tail(&pal(), Icon::Off, l, 40 * HOUR, &v, width)))
            .max()
            .unwrap_or(0);
        let bar = |l: &Limit| {
            row(l, 40 * HOUR, &v, width, widest)
                .chars()
                .skip(HEAD_WIDTH)
                .take_while(|c| matches!(c, '#' | '-' | '|'))
                .count()
        };

        assert_eq!(bar(&a), bar(&b));
    }

    #[test]
    fn the_countdown_counts_days_from_two_days_out_and_then_hours() {
        assert_eq!(countdown(9 * SECONDS_PER_DAY + 3 * HOUR), "9d");
        assert_eq!(countdown(2 * SECONDS_PER_DAY), "2d");
        assert_eq!(countdown(SECONDS_PER_DAY + 5 * HOUR), "1d 5h");
        assert_eq!(countdown(2 * HOUR + 600), "2h 10m");
        assert_eq!(countdown(-5), "0m");
    }

    #[test]
    fn dollars_drop_the_cents_from_one_hundred_up() {
        assert_eq!(dollars(412.4), "$412");
        assert_eq!(dollars(1234.5), "$1,235");
        assert_eq!(dollars(41.2), "$41.20");
        assert_eq!(dollars(0.0), "$0.00");
    }

    #[test]
    fn a_stale_reading_is_named_on_the_row() {
        let mut v = view_with(vec![limit(50.0)]);
        let mut l = limit(50.0);
        l.origin = Origin::Cached;
        v.cache_age = Some(7 * HOUR);
        assert_eq!(stale_text(&l, &v).as_deref(), Some("stale 7h 0m"));
        v.cache_age = Some(HOUR);
        assert_eq!(stale_text(&l, &v), None);
    }

    #[test]
    fn the_figures_line_keeps_what_is_left_and_drops_the_average_first() {
        let l = limit(50.0);
        let v = view_with(vec![l.clone()]);
        let now = 40 * HOUR;
        let at = |w: usize| text(&figures_line(&pal(), &l, now, &v, w).spans);

        let wide = at(150);
        let narrow = at(30);
        let no_average = at(100);

        assert!(!no_average.contains("avg"), "{no_average}");
        assert!(no_average.contains("manual, local"), "{no_average}");
        assert!(wide.contains("left 50%"), "{wide}");
        assert!(wide.contains("allow"), "{wide}");
        assert!(wide.contains("avg"), "{wide}");
        assert!(wide.contains("proj"), "{wide}");
        assert!(wide.contains("pace +10pt"), "{wide}");
        assert!(wide.contains("manual, local"), "{wide}");
        assert!(narrow.contains("left 50%"), "{narrow}");
        assert!(!narrow.contains("manual"), "{narrow}");
        assert!(!narrow.contains("allow"), "{narrow}");
    }

    #[test]
    fn the_spend_change_is_a_signed_percent_or_new() {
        assert_eq!(change_text(150.0, 100.0), "+50%");
        assert_eq!(change_text(50.0, 100.0), "-50%");
        assert_eq!(change_text(5.0, 0.0), "new");
    }
}
