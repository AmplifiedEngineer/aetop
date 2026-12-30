// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Insights section of the Session details panel: each tip with what it
//! can save, or what its prompts cost.

use super::fmt::{fit, money};
use super::panels::age;
use super::theme::{Palette, PaletteExt};
use crate::insights::{Insights, Tip};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::widgets;

const BULLET: &str = "\u{25cf} ";
const INDENT: usize = 2;
/// The rows the text of a tip can take.
const TEXT_ROWS: usize = 2;
/// Below this width there is no room for a title and its amount.
const MIN_WIDTH: usize = 40;

/// `text` in rows of at most `width`, the last one cut when it is too long.
pub(super) fn wrapped(text: &str, width: usize, rows: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(' ') {
        let fits = |row: &String| row.chars().count() + 1 + word.chars().count() <= width;
        let last_row = out.len() == rows;
        match out.last_mut() {
            Some(row) if last_row || fits(row) => {
                row.push(' ');
                row.push_str(word);
            }
            _ => out.push(word.to_string()),
        }
    }
    out.iter().map(|row| fit(row, width)).collect()
}

/// `left` and `right` at the two ends of a row.
fn ends(mut left: Vec<Span<'static>>, right: Span<'static>, width: usize) -> Line<'static> {
    let used: usize = left.iter().map(Span::width).sum();
    let gap = width.saturating_sub(used + right.width());
    left.push(Span::raw(" ".repeat(gap)));
    left.push(right);
    Line::from(left)
}

fn tip_lines(tip: &Tip, width: usize, pal: &Palette) -> Vec<Line<'static>> {
    let amount = match (tip.usd > 0.0, tip.saves) {
        (false, _) => Span::raw(""),
        (true, true) => Span::styled(
            format!("could save {}", money(tip.usd)),
            Style::default().fg(pal.color(pal.live)),
        ),
        (true, false) => widgets::dim(pal, format!("cost {}", money(tip.usd))).remove(0),
    };
    let room = width.saturating_sub(INDENT + amount.width() + 1);
    let title = vec![
        Span::styled(BULLET, Style::default().fg(pal.color(pal.hi))),
        Span::raw(fit(&tip.title, room)),
    ];
    let mut out = vec![ends(title, amount, width)];
    for row in wrapped(&tip.text, width.saturating_sub(INDENT), TEXT_ROWS) {
        let mut spans = widgets::dim(pal, row);
        spans.insert(0, Span::raw(" ".repeat(INDENT)));
        out.push(Line::from(spans));
    }
    out
}

/// The tips that fit whole in `rows`, under a heading. Nothing when none does.
pub(super) fn lines(
    insights: &Insights,
    now: i64,
    width: usize,
    rows: usize,
    pal: &Palette,
) -> Vec<Line<'static>> {
    if width < MIN_WIDTH {
        return Vec::new();
    }
    let mut heading = vec![Span::styled(
        "Insights",
        Style::default().add_modifier(Modifier::BOLD),
    )];
    let written = format!("written {} ago", age(now - insights.at));
    let room = width.saturating_sub(heading[0].width() + written.len() + 1);
    let by = fit(&format!("  by {}", insights.by), room);
    heading.extend(widgets::dim(pal, by));
    let mut out = vec![ends(heading, widgets::dim(pal, written).remove(0), width)];
    for tip in &insights.tips {
        let tip = tip_lines(tip, width, pal);
        if out.len() + tip.len() > rows {
            break;
        }
        out.extend(tip);
    }
    if out.len() == 1 {
        out.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_788_400_000;

    fn insights() -> Insights {
        let tip = |title: &str, usd, saves| Tip {
            title: title.into(),
            text: "word ".repeat(40).trim().into(),
            usd,
            saves,
        };
        Insights {
            at: NOW - 720,
            by: "Haiku".into(),
            tips: vec![
                tip("Compact sooner", 12.5, true),
                tip("Say what failed", 3.0, false),
                tip("Check the path", 0.0, false),
            ],
        }
    }

    fn drawn(width: usize, rows: usize) -> Vec<String> {
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());
        let lines = lines(&insights(), NOW, width, rows, &pal);
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn each_tip_ends_with_its_saving_or_its_cost() {
        let rows = drawn(100, 20);

        assert_eq!(rows.len(), 10);
        assert!(rows[0].starts_with("Insights  by Haiku") && rows[0].ends_with("written 12m ago"));
        assert!(rows[1].contains("Compact sooner") && rows[1].ends_with("could save $12.50"));
        assert!(rows[4].contains("Say what failed") && rows[4].ends_with(" cost $3.00"));
        assert!(!rows[7].contains('$'), "{:?}", rows[7]);
    }

    #[test]
    fn only_whole_tips_are_drawn_and_no_heading_stands_alone() {
        assert_eq!(drawn(100, 6).len(), 4);
        assert!(drawn(100, 3).is_empty());
        assert!(drawn(MIN_WIDTH - 1, 20).is_empty());
        for width in MIN_WIDTH..140 {
            for row in drawn(width, 20) {
                assert!(row.chars().count() <= width, "{width}: {row:?}");
            }
        }
    }
}
