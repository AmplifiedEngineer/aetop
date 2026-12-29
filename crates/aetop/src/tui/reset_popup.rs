// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The window `X` opens to ask before the usage history is deleted. Only `y`
//! confirms; every other key cancels, so one stray key never deletes it.

use super::frame::Window;
use super::theme::Palette;
use aekit::tui::ratatui::crossterm::event::KeyCode;
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::text::Line;
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;

/// The keys that confirm: `Y` too, so Caps Lock does not make the answer miss.
const CONFIRM: [KeyCode; 2] = [KeyCode::Char('y'), KeyCode::Char('Y')];

const WIDTH: u16 = 58;

/// What the window says, one line each.
const BODY: [&str; 5] = [
    "Delete the stored usage history and read it again from the",
    "session transcripts? Older usage with no transcript left",
    "is lost. A copy is saved in ~/.ae/aetop/backups first.",
    "The budget, the limit readings, the account names and the",
    "layout stay.",
];

/// True when the key is a yes; any other key cancels.
pub fn confirms(code: KeyCode) -> bool {
    CONFIRM.contains(&code)
}

pub fn render(frame: &mut Frame, area: Rect, pal: &Palette) {
    let window = Window {
        title: "Reset usage",
        ink: pal.error,
        width: WIDTH,
        height: BODY.len() as u16,
        keys: &[("y", "deletes"), ("any other key", "cancels")],
    };
    let content = super::frame::open(frame, area, pal, &window);
    let lines: Vec<Line> = BODY.iter().map(|l| Line::raw(*l)).collect();
    frame.render_widget(Paragraph::new(lines), content);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn y_confirms_in_either_case_and_nothing_else() {
        assert!(confirms(KeyCode::Char('y')));
        assert!(confirms(KeyCode::Char('Y')));
        for other in [
            KeyCode::Char('n'),
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Char('X'),
        ] {
            assert!(!confirms(other), "{other:?}");
        }
    }
}
