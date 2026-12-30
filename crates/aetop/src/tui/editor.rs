// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The layout editor: adds, removes, renames and reorders tabs and arranges the
//! panels of each, on the dashboard itself. It works on a copy of the layout,
//! and the app shows and stores it after every change. The cursor sits on a
//! panel, the picker puts each panel it offers on the tab until one is kept,
//! and the last changes can be undone.

use super::arrange::{self, Zone};
use super::layout::{Layout, PanelId, Tab, ALL, MAX_NAME, MAX_TABS};
use aekit::tui::ratatui::crossterm::event::{KeyCode, MouseButton, MouseEventKind};
use aekit::tui::ratatui::layout::{Position, Rect};
use std::collections::VecDeque;

/// How many changes `u` can take back.
const UNDO_DEPTH: usize = 20;

/// What the app does after a key in the editor.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    /// Close the editor; every valid change was already applied.
    Close,
    /// The user confirmed putting the layout and the screen setup back to
    /// the defaults.
    ResetAll,
}

/// The open picker. The panel it is on already shows on the tab.
#[derive(Debug, Clone)]
struct Picker {
    /// The line it is on, in the list of panels the tab lacked.
    at: usize,
    /// The layout and the cursor to go back to.
    before: Layout,
    slot: usize,
}

#[derive(Debug, Clone)]
pub struct Editor {
    pub layout: Layout,
    /// The last layout the app was asked to store.
    pub stored: Layout,
    /// The tab being edited.
    pub tab: usize,
    picker: Option<Picker>,
    /// The panel and the part of it under the pointer during a drag of `slot`:
    /// `Some(None)` while the pointer is on no other panel.
    drag: Option<Option<(usize, Zone)>>,
    /// The panel slot the arranging keys act on, in screen order.
    pub slot: usize,
    /// The layouts, each with the tab being edited, before the latest changes,
    /// oldest first.
    undo: VecDeque<(Layout, usize)>,
    /// The new name while a tab is being renamed.
    pub rename: Option<String>,
    /// True while the reset waits for a `y`.
    pub confirm_reset: bool,
    /// The last thing the user should know, such as why a key did nothing.
    pub message: Option<String>,
}

impl Editor {
    pub fn new(layout: &Layout, tab: usize) -> Editor {
        Editor {
            layout: layout.clone(),
            stored: layout.clone(),
            tab: tab.min(layout.tabs.len().saturating_sub(1)),
            picker: None,
            drag: None,
            slot: 0,
            undo: VecDeque::new(),
            rename: None,
            confirm_reset: false,
            message: None,
        }
    }

    fn current(&mut self) -> Option<&mut Tab> {
        self.layout.tabs.get_mut(self.tab)
    }

    /// Runs one key and remembers the layout before it when the key changed it.
    pub fn key(&mut self, code: KeyCode) -> Outcome {
        if self.rename.is_none()
            && self.picker.is_none()
            && !self.confirm_reset
            && code == KeyCode::Char('u')
        {
            self.message = None;
            self.undo();
            self.clamp_slot();
            return Outcome::Stay;
        }
        // A preview is no change yet: undo goes back to before the picker.
        let before = match &self.picker {
            Some(p) => p.before.clone(),
            None => self.layout.clone(),
        };
        let tab = self.tab;
        self.drag = None;
        let outcome = self.dispatch(code);
        self.remember(before, tab);
        outcome
    }

    /// Runs one mouse event on the panels as `panels` places them: a press
    /// selects, and a drag moves the panel to where the button is let go. The
    /// wheel steps through the picker.
    pub fn mouse(&mut self, kind: MouseEventKind, at: Position, panels: &[(PanelId, Rect)]) {
        if self.picker.is_some() {
            match kind {
                MouseEventKind::ScrollDown => drop(self.key(KeyCode::Down)),
                MouseEventKind::ScrollUp => drop(self.key(KeyCode::Up)),
                _ => {}
            }
            return;
        }
        if self.rename.is_some() || self.confirm_reset {
            return;
        }
        let under = panels
            .iter()
            .find(|(_, rect)| rect.contains(at))
            .and_then(|(id, rect)| {
                let tab = self.layout.tabs.get(self.tab)?;
                let slot = tab.panels.iter().position(|p| p == id)?;
                Some((slot, Zone::at(*rect, at)))
            });
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.message = None;
                self.drag = under.map(|(slot, _)| {
                    self.slot = slot;
                    None
                });
            }
            MouseEventKind::Drag(MouseButton::Left) if self.drag.is_some() => {
                self.drag = Some(under.filter(|(slot, _)| *slot != self.slot));
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(Some((to, zone))) = self.drag.take() {
                    let (before, tab) = (self.layout.clone(), self.tab);
                    self.arrange(|t, from| arrange::drop_on(t, from, to, zone));
                    self.remember(before, tab);
                }
            }
            _ => {}
        }
    }

    /// Keeps `before` for undo when the layout changed for good.
    fn remember(&mut self, before: Layout, tab: usize) {
        if self.picker.is_none() && self.layout != before {
            if self.undo.len() == UNDO_DEPTH {
                self.undo.pop_front();
            }
            self.undo.push_back((before, tab));
        }
        self.clamp_slot();
    }

    /// The line of the picker while it is open.
    pub fn picker(&self) -> Option<usize> {
        self.picker.as_ref().map(|p| p.at)
    }

    /// The panel the pointer drags `slot` over, and the part of it.
    pub fn drop_target(&self) -> Option<(usize, Zone)> {
        self.drag.flatten()
    }

    /// The panel at `slot` of the edited tab.
    pub fn panel(&self, slot: usize) -> Option<PanelId> {
        let tab = self.layout.tabs.get(self.tab)?;
        tab.panels.get(slot).copied()
    }

    /// Edits tab `to`, when there is one.
    pub fn pick_tab(&mut self, to: usize) {
        if self.picker.is_none() && self.rename.is_none() && to < self.layout.tabs.len() {
            self.tab = to;
            self.slot = 0;
        }
    }

    /// Keeps the cursor on a panel of the edited tab.
    fn clamp_slot(&mut self) {
        let panels = self.layout.tabs.get(self.tab).map_or(0, |t| t.panels.len());
        self.slot = self.slot.min(panels.saturating_sub(1));
    }

    fn undo(&mut self) {
        match self.undo.pop_back() {
            Some((layout, tab)) => {
                self.tab = tab.min(layout.tabs.len().saturating_sub(1));
                self.layout = layout;
            }
            None => self.message = Some("Nothing to undo".to_string()),
        }
    }

    fn dispatch(&mut self, code: KeyCode) -> Outcome {
        if self.rename.is_some() {
            self.rename_key(code);
            return Outcome::Stay;
        }
        if self.confirm_reset {
            self.confirm_reset = false;
            return if code == KeyCode::Char('y') {
                Outcome::ResetAll
            } else {
                Outcome::Stay
            };
        }
        if self.picker.is_some() {
            self.picker_key(code);
            return Outcome::Stay;
        }
        self.message = None;
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
            KeyCode::Down | KeyCode::Char('j') => self.look(1),
            KeyCode::Up | KeyCode::Char('k') => self.look(-1),
            KeyCode::Tab => self.go(1),
            KeyCode::BackTab => self.go(-1),
            KeyCode::Char(c @ '1'..='9') => self.pick_tab(c as usize - '1' as usize),
            KeyCode::Left | KeyCode::Char('h') => self.slot = self.slot.saturating_sub(1),
            KeyCode::Right | KeyCode::Char('l') => self.slot += 1,
            KeyCode::Char('H') => self.arrange(|t, s| arrange::move_sideways(t, s, -1)),
            KeyCode::Char('L') => self.arrange(|t, s| arrange::move_sideways(t, s, 1)),
            KeyCode::Char('K') => self.arrange(|t, s| arrange::move_vertically(t, s, -1)),
            KeyCode::Char('J') => self.arrange(|t, s| arrange::move_vertically(t, s, 1)),
            KeyCode::Char('f') => self.arrange(arrange::toggle_width),
            KeyCode::Char('w') => self.arrange(arrange::cycle_width),
            KeyCode::Char('d') => self.arrange(arrange::remove),
            KeyCode::Char('a') => self.open_picker(),
            KeyCode::Char('<') => self.move_tab(-1),
            KeyCode::Char('>') => self.move_tab(1),
            KeyCode::Char('n') => self.new_tab(),
            KeyCode::Char('x') => self.delete_tab(),
            KeyCode::Char('r') => {
                self.rename = self.layout.tabs.get(self.tab).map(|t| t.name.clone());
            }
            KeyCode::Char('R') => self.confirm_reset = true,
            _ => {}
        }
        Outcome::Stay
    }

    /// Edits the next or previous tab, wrapping around.
    fn go(&mut self, by: isize) {
        let n = self.layout.tabs.len().max(1) as isize;
        self.tab = (self.tab as isize + by).rem_euclid(n) as usize;
        self.slot = 0;
    }

    /// Applies one arranging operation to the edited tab and moves the cursor
    /// to where it says; a refusal leaves the tab as it was and says why.
    fn arrange(&mut self, op: impl FnOnce(&mut Tab, usize) -> Result<usize, String>) {
        let slot = self.slot;
        let Some(tab) = self.current() else { return };
        let before = arrange::pairs(tab);
        match op(tab, slot.min(tab.panels.len().saturating_sub(1))) {
            Ok(to) => {
                arrange::settle_widths(tab, &before);
                self.slot = to;
            }
            Err(why) => self.message = Some(why),
        }
    }

    /// Moves the cursor to the cell above or below it.
    fn look(&mut self, by: isize) {
        let Some(tab) = self.layout.tabs.get(self.tab) else {
            return;
        };
        if let Ok(to) = arrange::vertical_neighbour(tab, self.slot, by) {
            self.slot = to;
        }
    }

    /// The panels the edited tab does not show, or did not before the picker
    /// opened, in the order of the list.
    pub fn available(&self) -> Vec<PanelId> {
        let layout = self.picker.as_ref().map_or(&self.layout, |p| &p.before);
        let shown = layout.tabs.get(self.tab).map_or(&[][..], |t| &t.panels);
        ALL.iter()
            .copied()
            .filter(|p| !p.is_retired() && !shown.contains(p))
            .collect()
    }

    fn open_picker(&mut self) {
        if self.current().is_none() {
            return;
        }
        if self.available().is_empty() {
            self.message = Some("Every panel is already on the tab".to_string());
            return;
        }
        self.picker = Some(Picker {
            at: 0,
            before: self.layout.clone(),
            slot: self.slot,
        });
        self.preview(0);
        // A full tab takes no panel, so there is nothing to choose.
        if self.message.is_some() {
            self.picker = None;
        }
    }

    /// Puts panel `at` of the picker on the tab in place of the one before it.
    fn preview(&mut self, at: usize) {
        let choices = self.available();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.at = at.min(choices.len().saturating_sub(1));
        self.layout = picker.before.clone();
        if let Some(panel) = choices.get(picker.at).copied() {
            self.arrange(|t, _| arrange::add(t, panel));
        }
    }

    fn picker_key(&mut self, code: KeyCode) {
        let Some(at) = self.picker() else { return };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if let Some(p) = self.picker.take() {
                    self.layout = p.before;
                    self.slot = p.slot;
                }
            }
            KeyCode::Down | KeyCode::Right | KeyCode::Char('j' | 'l') => self.preview(at + 1),
            KeyCode::Up | KeyCode::Left | KeyCode::Char('k' | 'h') => {
                self.preview(at.saturating_sub(1));
            }
            KeyCode::Enter => self.picker = None,
            _ => {}
        }
    }

    fn move_tab(&mut self, by: isize) {
        let to = self.tab as isize + by;
        if to >= 0 && (to as usize) < self.layout.tabs.len() {
            self.layout.tabs.swap(self.tab, to as usize);
            self.tab = to as usize;
            self.slot = 0;
        }
    }

    fn new_tab(&mut self) {
        if self.layout.tabs.len() >= MAX_TABS {
            self.message = Some(format!("At most {MAX_TABS} tabs"));
            return;
        }
        let name = (1..)
            .map(|i| format!("Tab {i}"))
            .find(|n| {
                !self
                    .layout
                    .tabs
                    .iter()
                    .any(|t| t.name.eq_ignore_ascii_case(n))
            })
            .unwrap_or_default();
        let first = self
            .layout
            .tabs
            .get(self.tab)
            .and_then(|t| t.panels.get(self.slot))
            .copied()
            .unwrap_or(ALL[0]);
        self.layout.tabs.push(Tab {
            name,
            panels: vec![first],
            rows: None,
            wide: Vec::new(),
        });
        self.tab = self.layout.tabs.len() - 1;
        self.slot = 0;
    }

    fn delete_tab(&mut self) {
        if self.tab >= self.layout.tabs.len() {
            return;
        }
        self.layout.tabs.remove(self.tab);
        self.tab = self.tab.min(self.layout.tabs.len().saturating_sub(1));
        self.slot = 0;
    }

    fn rename_key(&mut self, code: KeyCode) {
        let Some(name) = self.rename.as_mut() else {
            return;
        };
        match code {
            KeyCode::Esc => self.rename = None,
            KeyCode::Backspace => {
                name.pop();
            }
            KeyCode::Char(c)
                if !c.is_control()
                    && !matches!(c, ';' | '=' | ',' | '|')
                    && name.chars().count() < MAX_NAME =>
            {
                name.push(c);
            }
            KeyCode::Enter => {
                let new = name.trim().to_string();
                let taken = self
                    .layout
                    .tabs
                    .iter()
                    .enumerate()
                    .any(|(i, t)| i != self.tab && t.name.eq_ignore_ascii_case(&new));
                if new.is_empty() {
                    self.message = Some("A tab needs a name".to_string());
                } else if taken {
                    self.message = Some(format!("The name {new:?} is taken"));
                } else {
                    if let Some(tab) = self.layout.tabs.get_mut(self.tab) {
                        tab.name = new;
                    }
                    self.rename = None;
                    self.message = None;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::layout::MAX_TAB_PANELS;

    /// The three tabs and seven panels of the layout before the burn-up
    /// panel, so these tests do not move with the default.
    const THREE_TABS: &str =
        "Charts=spend,tokens;Numbers=models,breakdown,projection;Sessions=live,sessions";

    fn editor() -> Editor {
        Editor::new(&Layout::parse(THREE_TABS).unwrap(), 0)
    }

    fn names(e: &Editor) -> Vec<&str> {
        e.layout.tabs.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn the_picker_lists_only_the_panels_the_tab_does_not_show() {
        // Arrange
        let mut e = editor();

        // Act
        e.key(KeyCode::Char('a'));

        // Assert
        let choices = e.available();
        assert_eq!(e.picker(), Some(0));
        assert!(!choices.contains(&PanelId::Spend) && !choices.contains(&PanelId::Tokens));
        assert!(!choices.contains(&PanelId::Projection));
        assert!(choices.contains(&PanelId::Hourly));
        assert_eq!(choices.len(), ALL.len() - 3);
    }

    #[test]
    fn enter_in_the_picker_adds_the_chosen_panel_at_the_end_and_closes_it() {
        // Arrange
        let mut e = editor();
        let second = e.available()[1];

        // Act
        e.key(KeyCode::Char('a'));
        e.key(KeyCode::Char('j'));
        e.key(KeyCode::Enter);

        // Assert
        assert_eq!(
            e.layout.tabs[0].panels,
            [PanelId::Spend, PanelId::Tokens, second]
        );
        assert_eq!(e.picker(), None);
        assert_eq!(e.slot, 2);
    }

    #[test]
    fn escape_in_the_picker_goes_back_to_the_editor_without_a_change() {
        // Arrange
        let mut e = editor();
        e.key(KeyCode::Char('a'));

        // Act
        let outcome = e.key(KeyCode::Esc);

        // Assert
        assert_eq!(outcome, Outcome::Stay);
        assert_eq!(e.picker(), None);
        assert_eq!(e.layout.tabs[0].panels, [PanelId::Spend, PanelId::Tokens]);
        assert!(e.undo.is_empty());
    }

    #[test]
    fn u_and_q_in_the_picker_neither_undo_nor_close_the_editor() {
        // Arrange
        let mut e = editor();
        e.key(KeyCode::Char('a'));
        e.key(KeyCode::Enter);
        let panels = e.layout.tabs[0].panels.clone();
        e.key(KeyCode::Char('a'));
        let previewed = e.layout.tabs[0].panels.clone();

        // Act
        let undo = e.key(KeyCode::Char('u'));
        let after_u = (e.picker(), e.layout.tabs[0].panels.clone());
        let quit = e.key(KeyCode::Char('q'));

        // Assert
        assert_eq!(undo, Outcome::Stay);
        assert_eq!(after_u, (Some(0), previewed));
        assert_eq!(quit, Outcome::Stay);
        assert_eq!(e.picker(), None);
        assert_eq!(e.layout.tabs[0].panels, panels);
    }

    #[test]
    fn a_on_a_tab_that_shows_every_panel_opens_no_picker_and_says_why() {
        // Arrange
        let all: Vec<&str> = ALL.iter().map(|p| p.word()).collect();
        let mut e = Editor::new(
            &Layout::parse(&format!("All={}", all.join(","))).unwrap(),
            0,
        );

        // Act
        e.key(KeyCode::Char('a'));

        // Assert
        assert_eq!(e.picker(), None);
        assert_eq!(
            e.message.as_deref(),
            Some("Every panel is already on the tab")
        );
    }

    #[test]
    fn the_picker_stops_at_its_first_and_last_line() {
        // Arrange
        let mut e = editor();
        e.key(KeyCode::Char('a'));
        let last = e.available().len() - 1;

        // Act
        for _ in 0..=ALL.len() {
            e.key(KeyCode::Char('j'));
        }
        let bottom = e.picker();
        for _ in 0..=ALL.len() {
            e.key(KeyCode::Char('k'));
        }

        // Assert
        assert_eq!(bottom, Some(last));
        assert_eq!(e.picker(), Some(0));
    }

    #[test]
    fn a_panel_added_to_an_arranged_tab_fills_the_last_row() {
        // Arrange
        let mut e = editor();
        e.layout = Layout::parse("A=spend,tokens|models").unwrap();
        e.tab = 0;

        // Act
        e.key(KeyCode::Char('a'));
        e.key(KeyCode::Enter);

        // Assert
        assert_eq!(e.layout.tabs[0].rows, Some(vec![2, 2]));
        assert_eq!(e.layout.tabs[0].panels.len(), 4);
    }

    #[test]
    fn j_and_k_move_the_cursor_to_the_cell_below_and_above() {
        // Arrange
        let mut e = editor();
        e.layout = Layout::parse("A=spend,tokens|models").unwrap();
        e.tab = 0;
        e.slot = 1;

        // Act
        e.key(KeyCode::Char('j'));
        let below = e.slot;
        e.key(KeyCode::Char('k'));

        // Assert
        assert_eq!(below, 2);
        assert_eq!(e.slot, 0);
    }

    fn press_all(e: &mut Editor, keys: &str) {
        for c in keys.chars() {
            e.key(KeyCode::Char(c));
        }
    }

    #[test]
    fn capital_j_and_k_move_the_slot_across_rows_and_the_cursor_follows() {
        // Arrange
        let mut e = editor();

        // Act
        press_all(&mut e, "J");

        // Assert
        assert_eq!(e.layout.tabs[0].panels, [PanelId::Tokens, PanelId::Spend]);
        assert_eq!(e.slot, 1);
        assert_eq!(e.layout.tabs[0].rows, None);
    }

    #[test]
    fn h_and_l_move_the_cursor_through_the_slots_and_stop_at_the_ends() {
        // Arrange
        let mut e = editor();

        // Act
        press_all(&mut e, "lll");
        let end = e.slot;
        press_all(&mut e, "hhh");

        // Assert
        assert_eq!(end, 1);
        assert_eq!(e.slot, 0);
    }

    #[test]
    fn f_splits_a_row_and_u_takes_the_change_back() {
        // Arrange
        let mut e = Editor::new(&Layout::parse("A=spend,tokens").unwrap(), 0);
        e.layout.tabs[0].rows = Some(vec![2]);

        // Act
        press_all(&mut e, "f");
        let split = e.layout.tabs[0].rows.clone();
        press_all(&mut e, "u");

        // Assert
        assert_eq!(split, Some(vec![1, 1]));
        assert_eq!(e.layout.tabs[0].rows, Some(vec![2]));
    }

    #[test]
    fn u_with_nothing_to_undo_says_so() {
        // Arrange
        let mut e = editor();

        // Act
        press_all(&mut e, "u");

        // Assert
        assert_eq!(e.message.as_deref(), Some("Nothing to undo"));
    }

    #[test]
    fn only_the_last_twenty_changes_can_be_undone() {
        // Arrange
        let mut e = editor();
        let original = e.layout.clone();

        // Act
        for i in 0..UNDO_DEPTH + 5 {
            press_all(&mut e, if i % 2 == 0 { "J" } else { "K" });
        }
        let kept = e.undo.len();
        for _ in 0..UNDO_DEPTH + 5 {
            press_all(&mut e, "u");
        }

        // Assert
        assert_eq!(kept, UNDO_DEPTH);
        assert!(e.undo.is_empty());
        assert_eq!(e.message.as_deref(), Some("Nothing to undo"));
        assert_ne!(e.layout, original);
    }

    #[test]
    fn undoing_a_tab_move_puts_the_cursor_back_on_the_tab_it_was_on() {
        // Arrange
        let mut e = editor();
        let first = e.layout.tabs[0].name.clone();

        // Act
        press_all(&mut e, ">u");

        // Assert
        assert_eq!(e.layout.tabs[0].name, first);
        assert_eq!(e.tab, 0);
    }

    #[test]
    fn undoing_a_new_tab_keeps_the_cursor_on_a_tab_that_exists() {
        // Arrange
        let mut e = editor();
        let tabs = e.layout.tabs.len();

        // Act
        press_all(&mut e, "nu");

        // Assert
        assert_eq!(e.layout.tabs.len(), tabs);
        assert!(e.tab < e.layout.tabs.len());
    }

    #[test]
    fn undoing_an_added_panel_pulls_the_cursor_back_onto_the_tab() {
        // Arrange
        let mut e = editor();
        press_all(&mut e, "a");
        e.key(KeyCode::Enter);
        press_all(&mut e, "ll");

        // Act
        press_all(&mut e, "u");

        // Assert
        assert_eq!(e.layout.tabs[0].panels.len(), 2);
        assert_eq!(e.slot, 1);
    }

    #[test]
    fn d_removes_the_cursor_slot() {
        // Arrange
        let mut e = editor();
        e.slot = 1;

        // Act
        press_all(&mut e, "d");

        // Assert
        assert_eq!(e.layout.tabs[0].panels, [PanelId::Spend]);
        assert_eq!(e.slot, 0);
    }

    #[test]
    fn a_refused_arranging_key_changes_nothing_and_leaves_no_undo_step() {
        // Arrange
        let mut e = Editor::new(&Layout::parse("Only=spend").unwrap(), 0);

        // Act
        press_all(&mut e, "dKH");

        // Assert
        assert_eq!(e.layout.tabs[0].panels, [PanelId::Spend]);
        assert!(e.undo.is_empty());
        assert!(e.message.is_some());
    }

    #[test]
    fn angle_keys_reorder_the_tabs_and_follow_the_moved_tab() {
        let mut e = editor();

        e.key(KeyCode::Char('>'));

        assert_eq!(names(&e), ["Numbers", "Charts", "Sessions"]);
        assert_eq!(e.tab, 1);
    }

    #[test]
    fn n_adds_a_uniquely_named_tab_and_x_deletes_it() {
        let mut e = editor();

        e.key(KeyCode::Char('n'));
        let added = names(&e).contains(&"Tab 1");
        e.key(KeyCode::Char('x'));

        assert!(added);
        assert_eq!(names(&e), ["Charts", "Numbers", "Sessions"]);
    }

    #[test]
    fn the_last_tab_can_be_deleted_and_a_new_one_added() {
        let mut e = Editor::new(&Layout::classic(), 0);

        press_all(&mut e, "x");
        let left = e.layout.tabs.len();
        // Keys that act on a tab do nothing without one.
        press_all(&mut e, "xadfwr<>HJKLhljkn");

        assert_eq!((left, e.layout.tabs.len()), (0, 1));
    }

    #[test]
    fn at_most_twelve_tabs_can_be_added() {
        let mut e = editor();
        for _ in 0..MAX_TABS + 1 {
            e.key(KeyCode::Char('n'));
        }

        assert_eq!(e.layout.tabs.len(), MAX_TABS);
    }

    #[test]
    fn rename_edits_the_name_and_refuses_a_taken_or_empty_one() {
        let mut e = editor();
        e.key(KeyCode::Char('r'));
        for _ in 0..6 {
            e.key(KeyCode::Backspace);
        }
        e.key(KeyCode::Enter);
        let empty_refused = e.rename.is_some();
        for c in "numbers".chars() {
            e.key(KeyCode::Char(c));
        }
        e.key(KeyCode::Enter);
        let taken_refused = e.rename.is_some();
        for _ in 0..7 {
            e.key(KeyCode::Backspace);
        }
        for c in "Money".chars() {
            e.key(KeyCode::Char(c));
        }
        e.key(KeyCode::Enter);

        assert!(empty_refused && taken_refused);
        assert_eq!(names(&e)[0], "Money");
        assert!(e.rename.is_none());
    }

    #[test]
    fn rename_drops_characters_the_layout_text_cannot_hold() {
        let mut e = editor();
        e.key(KeyCode::Char('r'));
        e.rename = Some(String::new());

        for c in "a;b=c,d|e".chars() {
            e.key(KeyCode::Char(c));
        }

        assert_eq!(e.rename.as_deref(), Some("abcde"));
    }

    #[test]
    fn escape_and_q_close_the_editor_and_w_and_s_do_nothing() {
        // Arrange
        let mut e = editor();

        // Act
        let saves = [KeyCode::Char('w'), KeyCode::Char('s')].map(|k| e.key(k));
        let esc = e.key(KeyCode::Esc);
        let q = e.key(KeyCode::Char('q'));

        // Assert
        assert_eq!(saves, [Outcome::Stay, Outcome::Stay]);
        assert_eq!((esc, q), (Outcome::Close, Outcome::Close));
        assert_eq!(e.layout, Layout::parse(THREE_TABS).unwrap());
    }

    #[test]
    fn capital_r_asks_first_and_only_y_confirms_the_reset() {
        for (answer, expected) in [
            ('y', Outcome::ResetAll),
            ('n', Outcome::Stay),
            ('Y', Outcome::Stay),
            ('x', Outcome::Stay),
        ] {
            // Arrange
            let mut e = editor();
            let asked = e.key(KeyCode::Char('R'));

            // Act
            let outcome = e.key(KeyCode::Char(answer));

            // Assert
            assert_eq!(asked, Outcome::Stay);
            assert_eq!(outcome, expected, "{answer}");
            assert!(!e.confirm_reset, "{answer}");
        }
    }

    #[test]
    fn undo_is_ignored_while_the_reset_question_is_showing() {
        // Arrange
        let mut e = editor();
        e.key(KeyCode::Char('d'));
        let edited = e.layout.clone();
        e.key(KeyCode::Char('R'));

        // Act
        let outcome = e.key(KeyCode::Char('u'));

        // Assert
        assert_eq!(outcome, Outcome::Stay);
        assert!(!e.confirm_reset);
        assert_eq!(e.layout, edited);
    }

    #[test]
    fn escape_answers_the_reset_question_with_no_and_does_not_close_the_editor() {
        // Arrange
        let mut e = editor();
        e.key(KeyCode::Char('R'));

        // Act
        let outcome = e.key(KeyCode::Esc);

        // Assert
        assert_eq!(outcome, Outcome::Stay);
        assert!(!e.confirm_reset);
    }

    #[test]
    fn tab_and_the_numbers_pick_the_tab_to_edit() {
        let mut e = editor();

        e.key(KeyCode::BackTab);
        let wrapped = e.tab;
        e.key(KeyCode::Tab);
        let first = e.tab;
        e.key(KeyCode::Char('2'));
        let second = e.tab;
        e.key(KeyCode::Char('9'));

        assert_eq!((wrapped, first, second, e.tab), (2, 0, 1, 1));
    }

    #[test]
    fn the_picker_shows_each_panel_on_the_tab_and_leaves_one_step_to_undo() {
        // Arrange
        let mut e = editor();
        let start = e.layout.clone();
        let choices = e.available();

        // Act
        e.key(KeyCode::Char('a'));
        let first = e.panel(e.slot);
        e.key(KeyCode::Right);
        let second = e.panel(e.slot);
        let steps = e.undo.len();
        e.key(KeyCode::Enter);
        e.key(KeyCode::Char('u'));

        // Assert
        assert_eq!((first, second), (Some(choices[0]), Some(choices[1])));
        assert_eq!(steps, 0);
        assert_eq!(e.layout, start);
    }

    /// Two panels side by side, 40 columns by 12 rows each.
    fn placed() -> [(PanelId, Rect); 2] {
        [
            (PanelId::Spend, Rect::new(0, 0, 40, 12)),
            (PanelId::Tokens, Rect::new(40, 0, 40, 12)),
        ]
    }

    const PRESS: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
    const DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);
    const RELEASE: MouseEventKind = MouseEventKind::Up(MouseButton::Left);

    #[test]
    fn a_drag_drops_the_panel_where_the_pointer_says() {
        // (pointer, zone, the text of the tab afterwards)
        for (x, y, zone, want) in [
            (60, 6, Zone::Swap, "tokens,spend"),
            (42, 6, Zone::Left, "spend,tokens|"),
            (78, 6, Zone::Right, "tokens,spend|"),
            (60, 0, Zone::Above, "spend|tokens"),
            (60, 11, Zone::Below, "tokens|spend"),
        ] {
            // Arrange
            let mut e = Editor::new(&Layout::parse("A=spend,tokens").unwrap(), 0);

            // Act
            e.mouse(PRESS, Position::new(5, 5), &placed());
            e.mouse(DRAG, Position::new(x, y), &placed());
            let target = e.drop_target();
            e.mouse(RELEASE, Position::new(x, y), &placed());

            // Assert
            assert_eq!(target, Some((1, zone)));
            assert_eq!(e.layout.to_text(), format!("A={want}"), "{zone:?}");
            assert_eq!(e.panel(e.slot), Some(PanelId::Spend), "{zone:?}");
            assert_eq!(e.drop_target(), None);
            e.key(KeyCode::Char('u'));
            assert_eq!(e.layout.to_text(), "A=spend,tokens");
        }
    }

    #[test]
    fn a_drag_that_ends_on_its_own_panel_or_on_none_changes_nothing() {
        for end in [Position::new(9, 2), Position::new(10, 30)] {
            let mut e = Editor::new(&Layout::parse("A=spend,tokens").unwrap(), 0);

            e.mouse(PRESS, Position::new(5, 5), &placed());
            e.mouse(DRAG, Position::new(60, 6), &placed());
            e.mouse(DRAG, end, &placed());
            e.mouse(RELEASE, end, &placed());

            assert_eq!(e.layout.to_text(), "A=spend,tokens");
            assert!(e.undo.is_empty());
        }
    }

    #[test]
    fn a_press_selects_and_the_mouse_does_nothing_while_a_name_is_typed() {
        let mut e = editor();
        e.mouse(PRESS, Position::new(60, 6), &placed());
        assert_eq!(e.slot, 1);

        e.key(KeyCode::Char('r'));
        e.mouse(PRESS, Position::new(5, 5), &placed());

        assert_eq!(e.slot, 1);
    }

    #[test]
    fn the_wheel_steps_through_the_picker() {
        let mut e = editor();
        e.key(KeyCode::Char('a'));

        e.mouse(MouseEventKind::ScrollDown, Position::new(5, 5), &placed());
        let down = e.picker();
        e.mouse(MouseEventKind::ScrollUp, Position::new(5, 5), &placed());

        assert_eq!((down, e.picker()), (Some(1), Some(0)));
    }

    #[test]
    fn escape_while_renaming_cancels_the_rename_and_keeps_the_editor_open() {
        let mut e = editor();
        e.key(KeyCode::Char('r'));
        e.key(KeyCode::Char('x'));

        let outcome = e.key(KeyCode::Esc);

        assert_eq!(outcome, Outcome::Stay);
        assert!(e.rename.is_none());
        assert_eq!(names(&e)[0], "Charts");
    }

    #[test]
    fn a_name_longer_than_the_limit_is_cut_while_typing() {
        let mut e = editor();
        e.key(KeyCode::Char('r'));
        e.rename = Some(String::new());

        for _ in 0..20 {
            e.key(KeyCode::Char('a'));
        }

        assert_eq!(
            e.rename.as_deref().map(|n| n.chars().count()),
            Some(MAX_NAME)
        );
    }

    #[test]
    fn moving_a_panel_past_either_end_changes_nothing_and_says_why() {
        // Arrange
        let mut e = editor();

        // Act
        e.key(KeyCode::Char('K'));
        let top = e.message.clone();
        e.slot = 1;
        e.key(KeyCode::Char('J'));

        // Assert
        assert_eq!(e.layout.tabs[0].panels, [PanelId::Spend, PanelId::Tokens]);
        assert!(top.is_some() && e.message.is_some());
    }

    #[test]
    fn moving_a_tab_past_either_end_changes_nothing() {
        let mut e = editor();

        e.key(KeyCode::Char('<'));
        e.tab = 2;
        e.key(KeyCode::Char('>'));

        assert_eq!(names(&e), ["Charts", "Numbers", "Sessions"]);
        assert_eq!(e.tab, 2);
    }

    #[test]
    fn deleting_the_last_tab_selects_the_new_last_tab() {
        let mut e = editor();
        e.tab = 2;

        e.key(KeyCode::Char('x'));

        assert_eq!(e.tab, 1);
    }

    #[test]
    fn k_moves_a_panel_earlier_and_a_successful_rename_clears_a_stale_message() {
        let mut e = editor();
        e.slot = 1;
        e.key(KeyCode::Char('K'));
        e.key(KeyCode::Char('r'));
        e.message = Some("old".into());
        e.rename = Some("Fresh".into());
        e.key(KeyCode::Enter);

        assert_eq!(e.layout.tabs[0].panels, [PanelId::Tokens, PanelId::Spend]);
        assert!(e.message.is_none());
    }

    fn add_a_grid_panel(e: &mut Editor) {
        e.key(KeyCode::Char('a'));
        if e.picker().is_some() {
            e.key(KeyCode::Enter);
        }
    }

    #[test]
    fn one_add_per_panel_fills_a_tab_to_eight_and_the_ninth_is_refused_with_a_message() {
        for text in ["A=spend", "A=spend|"] {
            // Arrange
            let mut e = Editor::new(&Layout::parse(text).unwrap(), 0);

            // Act
            for _ in 1..MAX_TAB_PANELS {
                add_a_grid_panel(&mut e);
            }
            let eight = e.layout.tabs[0].panels.len();
            add_a_grid_panel(&mut e);

            // Assert
            assert_eq!(eight, MAX_TAB_PANELS, "{text}");
            assert_eq!(e.layout.tabs[0].panels.len(), MAX_TAB_PANELS, "{text}");
            assert_eq!(
                e.message.as_deref(),
                Some("A tab holds at most 8 panels"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_tab_with_the_default_charts_rows_takes_eight_panels_one_action_each() {
        // Arrange
        let layout = Layout::default();
        let mut e = Editor::new(&layout, 0);

        // Act
        for _ in layout.tabs[0].panels.len()..MAX_TAB_PANELS {
            add_a_grid_panel(&mut e);
        }

        // Assert
        assert_eq!(e.layout.tabs[0].panels.len(), MAX_TAB_PANELS);
        assert!(e.message.is_none());
    }

    #[test]
    fn the_picker_never_offers_the_budget_word() {
        // Arrange
        let e = editor();

        // Act
        let words: Vec<&str> = e.available().iter().map(|p| p.word()).collect();

        // Assert
        assert!(!words.contains(&"budget"));
    }

    #[test]
    fn the_picker_offers_hourly_and_never_the_retired_projection_word() {
        // Arrange
        let e = editor();

        // Act
        let choices = e.available();

        // Assert
        assert!(choices.contains(&PanelId::Hourly));
        assert!(!choices.contains(&PanelId::Projection));
    }

    #[test]
    fn a_tab_that_holds_projection_still_shows_it_in_the_editor_and_d_removes_it() {
        // Arrange
        let mut e = Editor::new(&Layout::parse(THREE_TABS).unwrap(), 1);
        let at = e.layout.tabs[1]
            .panels
            .iter()
            .position(|p| *p == PanelId::Projection)
            .unwrap();
        e.slot = at;

        // Act
        e.key(KeyCode::Char('d'));

        // Assert
        assert!(!e.layout.tabs[1].panels.contains(&PanelId::Projection));
    }

    #[test]
    fn w_walks_the_widths_of_a_pair_and_a_wide_table_starts_with_two_columns() {
        let mut e = Editor::new(&Layout::parse("A=live,spend|models|hourly").unwrap(), 0);
        let text = |e: &Editor| e.layout.to_text();

        press_all(&mut e, "w");
        assert_eq!(text(&e), "A=live:2,spend|models|hourly");
        press_all(&mut e, "w");
        assert_eq!(text(&e), "A=live,spend:2|models|hourly");
        press_all(&mut e, "w");
        assert_eq!(text(&e), "A=live,spend|models|hourly");
        // Models joins the row of the hourly chart.
        e.slot = 2;
        press_all(&mut e, "f");
        assert_eq!(text(&e), "A=live,spend|models:2,hourly");
        press_all(&mut e, "f");
        assert_eq!(text(&e), "A=live,spend|models|hourly");
        press_all(&mut e, "w");
        assert!(e.message.is_some());
        press_all(&mut e, "u");
        assert_eq!(text(&e), "A=live,spend|models:2,hourly");
    }
}
