// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The small TV shown before the title in the header. It lives only in the
//! TUI: it is not in `--help`, JSON or any CLI text. The icon sits in a block
//! of exactly three cells, so the title starts in the same column whether the
//! terminal draws the emoji one or two cells wide.

pub use aekit::tui::glyphs::{Cue, Glyphs as Icon};

/// The TV emoji.
// To my friend Joshua. The first beta tester.
const TV: &str = "\u{1F4FA}";
/// Cells the icon block takes: the emoji plus padding.
const BLOCK_CELLS: usize = 3;

/// The text placed before the title: the emoji and padding to three cells, or
/// nothing.
pub fn prefix(icon: Icon) -> String {
    let cells = match icon {
        Icon::Off => return String::new(),
        Icon::Narrow => 1,
        Icon::Wide => 2,
    };
    let pad = BLOCK_CELLS - cells;
    format!("{TV}{}", " ".repeat(pad))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_mode_pads_one_cell() {
        assert_eq!(prefix(Icon::Wide), "\u{1F4FA} ");
    }

    #[test]
    fn narrow_mode_pads_two_cells() {
        assert_eq!(prefix(Icon::Narrow), "\u{1F4FA}  ");
    }

    #[test]
    fn both_modes_fill_the_same_block() {
        // Emoji cells plus pad cells is three in each mode.
        assert_eq!(prefix(Icon::Wide).chars().count(), 2);
        assert_eq!(prefix(Icon::Narrow).chars().count(), 3);
    }

    #[test]
    fn the_plain_text_mode_has_no_prefix() {
        assert_eq!(prefix(Icon::Off), "");
    }
}
