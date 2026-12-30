// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The one frame every panel, box and window wears: a rounded neutral border,
//! the title at the left of the top edge and quiet notes at its right.

use super::theme::{Ink, Palette};
use aekit::tui::ratatui::layout::{Constraint, Layout, Rect};
use aekit::tui::ratatui::style::{Color, Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use aekit::tui::ratatui::Frame;
use aekit::tui::PaletteExt;

/// Cells of a top edge that hold no text: the two corners and the line beside
/// each of them.
const EDGE_CELLS: usize = 4;
/// The blank cell on each side of a title or a note.
const TEXT_MARGIN: usize = 2;
/// The narrowest panel that keeps a blank column inside its border.
const PADDED_WIDTH: u16 = 40;

fn fg(pal: &Palette, ink: Ink) -> Style {
    Style::default().fg(pal.color(ink))
}

/// The text of a note, in the secondary color.
pub(super) fn dim(pal: &Palette, text: impl Into<String>) -> Vec<Span<'static>> {
    vec![Span::styled(text.into(), fg(pal, pal.inactive))]
}

fn width(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum::<usize>() + TEXT_MARGIN
}

fn spaced(mut spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    spans.insert(0, Span::raw(" "));
    spans.push(Span::raw(" "));
    spans
}

/// The cells a note can take beside `title` on a box `area` wide.
pub(super) fn note_room(area: Rect, title: &str) -> usize {
    usize::from(area.width).saturating_sub(EDGE_CELLS + title.chars().count() + 2 * TEXT_MARGIN)
}

/// A panel frame. The panel with the focus wears the accent; without color its
/// title is reversed instead. A note that does not fit beside the title and
/// the notes before it is left out.
pub(super) fn panel(
    pal: &Palette,
    area: Rect,
    title: &str,
    notes: Vec<Vec<Span<'static>>>,
    focused: bool,
) -> Block<'static> {
    let mut name = fg(pal, pal.title).add_modifier(Modifier::BOLD);
    if focused && pal.mono {
        name = name.add_modifier(Modifier::REVERSED);
    }
    let edge = fg(pal, if focused { pal.hi } else { pal.border });
    let mut block = boxed(pal, edge, title, name).padding(padding(area));
    let mut room = note_room(area, title) + TEXT_MARGIN;
    for note in notes {
        let need = width(&note);
        if need > room {
            continue;
        }
        room = room.saturating_sub(need + 1);
        let mut spans = spaced(note);
        spans.push(Span::styled("\u{2500}", edge));
        block = block.title(Line::from(spans).right_aligned());
    }
    block
}

/// The blank columns inside the border of a panel, none on a narrow one.
pub(super) fn padding(area: Rect) -> Padding {
    Padding::horizontal(u16::from(area.width >= PADDED_WIDTH))
}

/// A note that starts with the key that acts on it.
pub(super) fn key_note(pal: &Palette, key: &str, text: &str) -> Line<'static> {
    let accent = fg(pal, pal.hi).add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::raw(" "), Span::styled(key.to_string(), accent)];
    spans.extend(dim(pal, format!(" {text} ")));
    spans.push(Span::styled("\u{2500}", fg(pal, pal.border)));
    Line::from(spans)
}

/// A small box whose title is quiet, for a figure that is louder than its name.
pub(super) fn quiet(pal: &Palette, title: &str) -> Block<'static> {
    boxed(pal, fg(pal, pal.border), title, fg(pal, pal.inactive)).padding(Padding::horizontal(1))
}

/// The box of a message among the panels, in `ink`.
pub(super) fn message(pal: &Palette, ink: Ink, title: &str) -> Block<'static> {
    let edge = fg(pal, ink);
    boxed(pal, edge, title, edge.add_modifier(Modifier::BOLD)).padding(Padding::horizontal(1))
}

/// A window over the screen.
pub(super) struct Window<'a> {
    pub title: &'a str,
    /// The color of the border and the keys: the accent, or the alarm color
    /// for a question that deletes something.
    pub ink: Ink,
    /// The size of what the window holds, less where the screen is smaller.
    pub width: u16,
    pub height: u16,
    /// Each key with what it does, on the last row.
    pub keys: &'a [(&'a str, &'a str)],
}

/// The columns a window takes besides its content: border and padding.
pub(super) const WINDOW_COLUMNS: u16 = 2 + 2 * WINDOW_PAD;
const WINDOW_PAD: u16 = 2;
/// The rows a window takes besides its content: border and keys.
const WINDOW_ROWS: u16 = 3;
/// The blank rows above the content and above the keys, on a screen with room.
const WINDOW_AIR: u16 = 2;
/// The rows of the screen that stay in view around a window.
const WINDOW_MARGIN: u16 = 2;

/// The rows of content a window of `height` rows shows on `area`.
pub(super) fn window_rows(area: Rect, height: u16) -> u16 {
    height.min(area.height.saturating_sub(WINDOW_ROWS + WINDOW_MARGIN))
}

/// Fades the screen, opens the window in the middle and returns the place of
/// its content.
pub(super) fn open(screen: &mut Frame, area: Rect, pal: &Palette, window: &Window) -> Rect {
    fade(screen, area, pal);
    let rows = window_rows(area, window.height);
    let roomy = rows + WINDOW_ROWS + WINDOW_AIR + WINDOW_MARGIN <= area.height;
    let air = u16::from(roomy);
    let rect = area.centered(
        Constraint::Length((window.width + WINDOW_COLUMNS).min(area.width)),
        Constraint::Length(rows + WINDOW_ROWS + 2 * air),
    );
    let edge = fg(pal, window.ink);
    let block = boxed(
        pal,
        edge,
        window.title,
        fg(pal, pal.title).add_modifier(Modifier::BOLD),
    )
    .padding(Padding::horizontal(WINDOW_PAD))
    .style(fg(pal, pal.fg).bg(pal.color(pal.surface)));
    let inner = block.inner(rect);
    screen.render_widget(Clear, rect);
    screen.render_widget(block, rect);
    let [_, content, _, keys] = Layout::vertical([
        Constraint::Length(air),
        Constraint::Min(0),
        Constraint::Length(air),
        Constraint::Length(1),
    ])
    .areas(inner);
    screen.render_widget(Paragraph::new(key_line(pal, window.ink, window.keys)), keys);
    content
}

/// Keys and what they do, on one line.
pub(super) fn key_line(pal: &Palette, ink: Ink, keys: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, text) in keys {
        if !spans.is_empty() {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(
            key.to_string(),
            fg(pal, ink).add_modifier(Modifier::BOLD),
        ));
        spans.extend(dim(pal, format!(" {text}")));
    }
    Line::from(spans)
}

/// Fades everything on `area`, so the window over it is the one thing to read.
/// Without color the text is drawn dim instead.
fn fade(screen: &mut Frame, area: Rect, pal: &Palette) {
    let buf = screen.buffer_mut();
    for at in area.positions() {
        let cell = &mut buf[at];
        if pal.mono {
            cell.modifier = Modifier::DIM;
            continue;
        }
        cell.modifier = Modifier::empty();
        cell.fg = pal.behind(cell.fg);
        // A fill cannot blend into a ground the terminal picks, so it goes.
        let ground = pal.color(pal.bg);
        cell.bg = match (cell.bg, ground) {
            (filled @ Color::Rgb(..), Color::Rgb(..)) => pal.behind(filled),
            _ => ground,
        };
    }
}

fn boxed(pal: &Palette, edge: Style, title: &str, name: Style) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .style(Style::default().bg(pal.color(pal.panel)))
        .border_style(edge)
        .title(Line::from(vec![
            Span::styled("\u{2500}", edge),
            Span::styled(format!(" {title} "), name),
        ]))
}
