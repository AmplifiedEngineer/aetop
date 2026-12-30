// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The layout editor on the dashboard itself. The panels stay where they are,
//! with their real figures, so every change shows its result at once. The
//! controls take the place of the boxes above the panels, which keeps each
//! panel at the size it has without the editor.

use super::arrange::Zone;
use super::editor::Editor;
use super::icon::{Cue, Icon};
use super::layout::PanelId;
use super::theme::{Palette, PaletteExt};
use super::view::Hidden;
use aekit::tui::ratatui::layout::{Position, Rect};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;
use aekit::tui::widgets::{self, KeyHints, Panel};

type Keys = [(&'static str, &'static str)];

const PANEL_KEYS: &Keys = &[
    ("arrows", "select"),
    ("Shift+arrows", "move"),
    ("w", "width"),
    ("f", "split or join row"),
    ("a", "add"),
    ("d", "remove"),
];
const TAB_KEYS: &Keys = &[
    ("Tab", "next tab"),
    ("n", "new"),
    ("r", "rename"),
    ("x", "delete"),
    ("< >", "reorder"),
];
const ADD_KEYS: &Keys = &[
    ("arrows", "try another"),
    ("Enter", "keep"),
    ("Esc", "cancel"),
];
const DONE_KEYS: &Keys = &[("Esc", "done"), ("u", "undo"), ("R", "reset")];
/// The characters the edge of a panel is made of.
const EDGES: [&str; 6] = [
    "\u{2500}", "\u{2502}", "\u{256d}", "\u{256e}", "\u{256f}", "\u{2570}",
];

fn accent(pal: &Palette) -> Style {
    Style::default()
        .fg(pal.color(pal.hi))
        .add_modifier(Modifier::BOLD)
}

/// The controls: what is selected or asked, then the keys.
pub(super) fn controls(screen: &mut Frame, area: Rect, ed: &Editor, pal: &Palette, icon: Icon) {
    let (title, note) = match ed.picker() {
        Some(_) => ("Add a panel", "shown below as it will look"),
        None => ("Edit layout", "or drag a panel with the mouse"),
    };
    let block = Panel::new(title)
        .note(widgets::dim(pal, note))
        .focused(true)
        .block(pal, area);
    let width = usize::from(block.inner(area).width);
    let mut lines = vec![status(ed, pal, icon)];
    match ed.picker() {
        Some(at) => {
            lines.push(choices(ed, at, pal, width));
            lines.push(KeyHints::new(ADD_KEYS).line(pal));
        }
        None => {
            lines.push(KeyHints::new(PANEL_KEYS).line(pal));
            lines.push(KeyHints::new(TAB_KEYS).line(pal));
        }
    }
    screen.render_widget(Paragraph::new(lines).block(block), area);
}

/// A question, a refusal, what a drop would do, or the selected panel.
fn status(ed: &Editor, pal: &Palette, icon: Icon) -> Line<'static> {
    if let Some(name) = &ed.rename {
        let refused = ed.message.as_ref().map(|why| format!("{why}. "));
        return Line::styled(
            format!(
                "{}New name: {name}_   Enter apply   Esc cancel",
                refused.unwrap_or_default()
            ),
            accent(pal),
        );
    }
    if ed.confirm_reset {
        return Line::styled(
            "Reset layout and view settings to the defaults? [y/N]",
            accent(pal),
        );
    }
    if let Some(why) = &ed.message {
        let alarm = Style::default()
            .fg(pal.color(pal.error))
            .add_modifier(Modifier::BOLD);
        return Line::styled(format!("{}{why}", icon.mark(Cue::Alert)), alarm);
    }
    let name = |slot: usize| ed.panel(slot).map_or("", PanelId::label);
    if let Some((to, zone)) = ed.drop_target() {
        let what = match zone {
            Zone::Swap => format!("swaps with {}", name(to)),
            Zone::Left => format!("goes left of {}", name(to)),
            Zone::Right => format!("goes right of {}", name(to)),
            Zone::Above => format!("gets a row above {}", name(to)),
            Zone::Below => format!("gets a row below {}", name(to)),
        };
        return Line::styled(format!("{} {what}", name(ed.slot)), accent(pal));
    }
    let Some(panel) = ed.panel(ed.slot) else {
        return Line::raw("");
    };
    let mut spans = vec![Span::styled(panel.label(), accent(pal)), Span::raw("  ")];
    spans.push(Span::raw(panel.describe()));
    Line::from(spans)
}

/// The panels the tab does not show on one line, from the first that lets the
/// chosen one fit.
fn choices(ed: &Editor, at: usize, pal: &Palette, width: usize) -> Line<'static> {
    let names: Vec<String> = ed
        .available()
        .iter()
        .map(|id| format!(" {} ", id.label()))
        .collect();
    let end = (at + 1).min(names.len());
    let start = (0..end)
        .find(|from| names[*from..end].iter().map(String::len).sum::<usize>() <= width)
        .unwrap_or(0);
    let chosen = if pal.mono {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
            .fg(pal.color(pal.on_hi))
            .bg(pal.color(pal.hi))
    };
    let dim = Style::default().fg(pal.color(pal.inactive));
    Line::from(
        names
            .into_iter()
            .enumerate()
            .skip(start)
            .map(|(i, name)| Span::styled(name, if i == at { chosen } else { dim }))
            .collect::<Vec<_>>(),
    )
}

/// The panels as plain frames that say what each one shows, for a screen with
/// no figures to draw.
pub(super) fn placeholders(screen: &mut Frame, panels: &[(PanelId, Rect)], pal: &Palette) {
    for (id, rect) in panels {
        let block = Panel::new(id.label()).block(pal, *rect);
        let text = Line::from(widgets::dim(pal, id.describe()));
        screen.render_widget(Paragraph::new(text).block(block), *rect);
    }
}

/// Marks the selected panel on the dashboard and, during a drag, the place the
/// panel would take.
pub(super) fn marks(screen: &mut Frame, panels: &[(PanelId, Rect)], ed: &Editor, pal: &Palette) {
    let selected = ed.panel(ed.slot);
    for (id, rect) in panels {
        outline(screen, *rect, pal, selected == Some(*id));
    }
    let Some((to, zone)) = ed.drop_target() else {
        return;
    };
    let target = ed.panel(to);
    let Some((_, rect)) = panels.iter().find(|(id, _)| Some(*id) == target) else {
        return;
    };
    let ground = if pal.mono {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
            .fg(pal.color(pal.on_hi))
            .bg(pal.color(pal.hi))
    };
    screen.buffer_mut().set_style(zone.part_of(*rect), ground);
}

/// Colors the edge of one panel: the accent for the selected one. Without
/// color its top row is reversed instead.
fn outline(screen: &mut Frame, rect: Rect, pal: &Palette, selected: bool) {
    let ink = pal.color(if selected { pal.hi } else { pal.border });
    let inside = Rect::new(
        rect.x + 1,
        rect.y + 1,
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    );
    let buf = screen.buffer_mut();
    for at in rect.positions().filter(|p: &Position| !inside.contains(*p)) {
        let cell = &mut buf[at];
        if EDGES.contains(&cell.symbol()) {
            cell.fg = ink;
        }
        if pal.mono && at.y == rect.y {
            cell.modifier.set(Modifier::REVERSED, selected);
        }
    }
}

/// The last row while the editor is open.
pub(super) fn footer(pal: &Palette, width: u16, hidden: Option<Hidden>) -> Line<'static> {
    let mut line = KeyHints::new(DONE_KEYS).line(pal);
    line.spans.insert(0, Span::raw(" "));
    let note = match hidden {
        Some(h) => format!("{} hidden, {} rows show all ", h.count, h.needs_height),
        None => "changes are saved as you make them ".to_string(),
    };
    let gap = usize::from(width).saturating_sub(line.width() + note.chars().count());
    line.spans.push(Span::raw(" ".repeat(gap)));
    line.spans.extend(widgets::dim(pal, note));
    line
}
