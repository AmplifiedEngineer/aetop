// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The window `b` opens to set the manual monthly budget. The amount goes to
//! `usage.budget.monthlyUsd` through the host, so each program stores it in
//! its own config. A detected limit still wins over it.

use super::frame::Window;
use super::theme::Palette;
use aekit::tui::ratatui::crossterm::event::KeyCode;
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;
use aekit::tui::PaletteExt;

/// The setting the popup writes.
pub const KEY: &str = "usage.budget.monthlyUsd";

/// The longest amount the field takes.
const MAX_CHARS: usize = 16;

/// What a key did to the popup.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Stay,
    Close,
    /// Store this many dollars; 0 clears the budget.
    Save(f64),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BudgetPopup {
    pub text: String,
    pub error: Option<String>,
}

/// Dollars from what was typed. A leading `$` and commas are ignored.
pub fn parse(text: &str) -> Result<f64, String> {
    let cleaned: String = text
        .trim()
        .trim_start_matches('$')
        .chars()
        .filter(|c| *c != ',')
        .collect();
    match cleaned.parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 0.0 => Ok(n),
        _ => Err("Type a number of dollars, 0 or more".to_string()),
    }
}

impl BudgetPopup {
    pub fn key(&mut self, code: KeyCode) -> Outcome {
        self.error = None;
        match code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Enter => match parse(&self.text) {
                Ok(usd) => Outcome::Save(usd),
                Err(why) => {
                    self.error = Some(why);
                    Outcome::Stay
                }
            },
            KeyCode::Backspace => {
                self.text.pop();
                Outcome::Stay
            }
            KeyCode::Char(c) if self.text.chars().count() < MAX_CHARS => {
                self.text.push(c);
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }
}

/// The size of the window: the question, the field, and what is wrong with it.
const WIDTH: u16 = 46;
const HEIGHT: u16 = 4;
/// The cells of the field, one more than the longest amount.
const FIELD: usize = MAX_CHARS + 1;

pub fn render(frame: &mut Frame, area: Rect, popup: &BudgetPopup, pal: &Palette) {
    let window = Window {
        title: "Monthly budget",
        ink: pal.hi,
        width: WIDTH,
        height: HEIGHT,
        keys: &[("Enter", "saves"), ("Esc", "cancels")],
    };
    let content = super::frame::open(frame, area, pal, &window);
    let accent = Style::default()
        .fg(pal.color(pal.hi))
        .add_modifier(Modifier::BOLD);
    let field = if pal.mono {
        Style::default().add_modifier(Modifier::UNDERLINED)
    } else {
        Style::default()
            .fg(pal.color(pal.sel_fg))
            .bg(pal.color(pal.sel_bg))
    };
    let last = match &popup.error {
        Some(why) => Line::styled(why.clone(), Style::default().fg(pal.color(pal.error))),
        None => Line::from(super::frame::dim(
            pal,
            "A limit your plan reports wins over it.",
        )),
    };
    let lines = vec![
        Line::raw("How much may you spend a month, in USD?"),
        Line::from(vec![
            Span::styled("$ ", accent),
            Span::styled(format!("{:<FIELD$}", format!("{}_", popup.text)), field),
            Span::styled(
                "  0 clears it",
                Style::default().fg(pal.color(pal.inactive)),
            ),
        ]),
        Line::raw(""),
        last,
    ];
    frame.render_widget(Paragraph::new(lines), content);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dollar_sign_and_commas_are_ignored() {
        assert_eq!(parse("$1,000"), Ok(1000.0));
        assert_eq!(parse(" 250.5 "), Ok(250.5));
        assert_eq!(parse("0"), Ok(0.0));
    }

    #[test]
    fn text_that_is_not_a_non_negative_number_is_refused() {
        for bad in ["", "abc", "-5", "NaN", "inf"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn enter_saves_a_good_amount_and_keeps_the_popup_on_a_bad_one() {
        let mut p = BudgetPopup::default();
        p.key(KeyCode::Char('x'));
        assert_eq!(p.key(KeyCode::Enter), Outcome::Stay);
        assert!(p.error.is_some());
        p.key(KeyCode::Backspace);
        for c in "1000".chars() {
            p.key(KeyCode::Char(c));
        }
        assert_eq!(p.key(KeyCode::Enter), Outcome::Save(1000.0));
        assert_eq!(BudgetPopup::default().key(KeyCode::Esc), Outcome::Close);
    }
}
