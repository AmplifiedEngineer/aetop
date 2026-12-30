// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Every key the view handles, in one table. The key handler looks keys up
//! here, the footer takes its hints from here and the help window is built
//! from here, so none of them can drift from the keys that really work.

use aekit::tui::keys::{self, Binding};
pub use aekit::tui::keys::{HelpLine, Hint, ALL_PANELS};
use aekit::tui::ratatui::crossterm::event::KeyCode;

/// What a key does. `App::run` has one arm for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Quit,
    Theme,
    MaskAccount,
    LastWeek,
    LastMonth,
    CycleRange,
    Filter,
    ClearFilter,
    NextPanel,
    PrevPanel,
    NextTab,
    PrevTab,
    GoTab,
    CursorLeft,
    CursorRight,
    First,
    Last,
    Down,
    Up,
    PageDown,
    PageUp,
    NextView,
    Sort,
    SortFlip,
    Pick,
    Sessions,
    EditLayout,
    Help,
    Refresh,
    Budget,
    Details,
    Zone,
    Account,
    Machine,
    ResetUsage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Navigation,
    Periods,
    Views,
    Sorting,
    Filtering,
    Refresh,
    Quit,
}

impl Group {
    pub const fn title(self) -> &'static str {
        match self {
            Group::Navigation => "Navigation",
            Group::Periods => "Periods",
            Group::Views => "Views",
            Group::Sorting => "Sorting",
            Group::Filtering => "Filtering",
            Group::Refresh => "Refresh",
            Group::Quit => "Quit",
        }
    }
}

const fn c(ch: char) -> KeyCode {
    KeyCode::Char(ch)
}

pub const BINDINGS: &[Binding<Cmd>] = &[
    Binding::new(
        Cmd::NextPanel,
        &[KeyCode::Tab],
        "Tab",
        Group::Navigation.title(),
        "Focus the next panel of the tab",
    )
    .hint("Tab", "panel", 0),
    Binding::new(
        Cmd::PrevPanel,
        &[KeyCode::BackTab],
        "Shift-Tab",
        Group::Navigation.title(),
        "Focus the previous panel of the tab",
    ),
    Binding::new(
        Cmd::GoTab,
        &[
            c('1'),
            c('2'),
            c('3'),
            c('4'),
            c('5'),
            c('6'),
            c('7'),
            c('8'),
            c('9'),
            KeyCode::F(1),
            KeyCode::F(2),
            KeyCode::F(3),
            KeyCode::F(4),
            KeyCode::F(5),
            KeyCode::F(6),
            KeyCode::F(7),
            KeyCode::F(8),
            KeyCode::F(9),
            KeyCode::F(10),
            KeyCode::F(11),
            KeyCode::F(12),
        ],
        "1 to 9",
        Group::Navigation.title(),
        "Show a tab by its number, or F1 to F12",
    ),
    Binding::new(
        Cmd::NextTab,
        &[c(']')],
        "]",
        Group::Navigation.title(),
        "Show the next tab",
    ),
    Binding::new(
        Cmd::PrevTab,
        &[c('[')],
        "[",
        Group::Navigation.title(),
        "Show the previous tab",
    ),
    Binding::new(
        Cmd::Down,
        &[KeyCode::Down, c('j')],
        "Down, j",
        Group::Navigation.title(),
        "Select the next row",
    )
    .panels("tables"),
    Binding::new(
        Cmd::Up,
        &[KeyCode::Up, c('k')],
        "Up, k",
        Group::Navigation.title(),
        "Select the previous row",
    )
    .panels("tables"),
    Binding::new(
        Cmd::PageDown,
        &[KeyCode::PageDown],
        "PgDn",
        Group::Navigation.title(),
        "Move five rows down",
    )
    .panels("tables"),
    Binding::new(
        Cmd::PageUp,
        &[KeyCode::PageUp],
        "PgUp",
        Group::Navigation.title(),
        "Move five rows up",
    )
    .panels("tables"),
    Binding::new(
        Cmd::First,
        &[KeyCode::Home, c('g')],
        "Home, g",
        Group::Navigation.title(),
        "First row, or first day of a chart",
    )
    .panels("tables, charts"),
    Binding::new(
        Cmd::Last,
        &[KeyCode::End, c('G')],
        "End, G",
        Group::Navigation.title(),
        "Last row, or last day of a chart",
    )
    .panels("tables, charts"),
    Binding::new(
        Cmd::CursorLeft,
        &[KeyCode::Left, c('h')],
        "Left, h",
        Group::Navigation.title(),
        "Move the chart cursor one bar back",
    )
    .panels("charts"),
    Binding::new(
        Cmd::CursorRight,
        &[KeyCode::Right, c('l')],
        "Right, l",
        Group::Navigation.title(),
        "Move the chart cursor one bar forward",
    )
    .panels("charts"),
    Binding::new(
        Cmd::LastWeek,
        &[c('W')],
        "W",
        Group::Periods.title(),
        "Show last week",
    ),
    Binding::new(
        Cmd::LastMonth,
        &[c('M')],
        "M",
        Group::Periods.title(),
        "Show last month",
    ),
    Binding::new(
        Cmd::CycleRange,
        &[c('r')],
        "r",
        Group::Periods.title(),
        "Cycle today, this week, this month, all",
    )
    .hint("r", "range", 1),
    Binding::new(
        Cmd::NextView,
        &[c('v')],
        "v",
        Group::Views.title(),
        "Next view of the focused panel",
    )
    .panels("Spend, Projects")
    .hint("v", "view", 2),
    Binding::new(
        Cmd::Theme,
        &[c('t')],
        "t",
        Group::Views.title(),
        "Next color theme (off with NO_COLOR)",
    )
    .hint("t", "theme", 3),
    Binding::new(
        Cmd::MaskAccount,
        &[c('o')],
        "o",
        Group::Views.title(),
        "Mask the account email, and save it",
    ),
    Binding::new(
        Cmd::Account,
        &[c('u'), c('U')],
        "u, U",
        Group::Filtering.title(),
        "Next account; U shows all, or the newest",
    ),
    Binding::new(
        Cmd::Machine,
        &[c('x')],
        "x",
        Group::Filtering.title(),
        "Next machine, then all machines",
    ),
    Binding::new(
        Cmd::Zone,
        &[c('z')],
        "z",
        Group::Periods.title(),
        "Switch between local time and UTC",
    ),
    Binding::new(
        Cmd::Sessions,
        &[c('p')],
        "p",
        Group::Views.title(),
        "Open the full screen Sessions list",
    ),
    Binding::new(
        Cmd::EditLayout,
        &[c('e')],
        "e",
        Group::Views.title(),
        "Edit the tabs and the panels on each",
    )
    .hint("e", "layout", 4),
    Binding::new(
        Cmd::Help,
        &[c('?')],
        "?",
        Group::Views.title(),
        "Show this help",
    )
    .hint("?", "help", 5),
    Binding::new(
        Cmd::Sort,
        &[c('s')],
        "s",
        Group::Sorting.title(),
        "Sort by the next column",
    )
    .panels("tables"),
    Binding::new(
        Cmd::SortFlip,
        &[c('S')],
        "S",
        Group::Sorting.title(),
        "Reverse the sort order",
    )
    .panels("tables"),
    Binding::new(
        Cmd::Filter,
        &[c('/')],
        "/",
        Group::Filtering.title(),
        "Type a filter on any field",
    ),
    Binding::new(
        Cmd::Pick,
        &[KeyCode::Enter],
        "Enter",
        Group::Filtering.title(),
        "Read a session, or filter to the row",
    )
    .panels("tables"),
    Binding::new(
        Cmd::ClearFilter,
        &[c('c')],
        "c",
        Group::Filtering.title(),
        "Clear the filter",
    ),
    Binding::new(
        Cmd::Refresh,
        &[c('R'), c('B')],
        "R, B",
        Group::Refresh.title(),
        "Read usage and budget limits now",
    ),
    Binding::new(
        Cmd::Budget,
        &[c('b')],
        "b",
        Group::Refresh.title(),
        "Set the manual monthly budget",
    ),
    Binding::new(
        Cmd::Details,
        &[c('i')],
        "i",
        Group::Views.title(),
        "Show the figures behind the boxes",
    )
    .panels("boxes"),
    Binding::new(
        Cmd::ResetUsage,
        &[c('X')],
        "X",
        Group::Refresh.title(),
        "Delete usage history, asks to confirm",
    ),
    Binding::new(
        Cmd::Quit,
        &[c('q'), KeyCode::Esc],
        "q, Esc",
        Group::Quit.title(),
        "Quit",
    )
    .hint("q", "quit", 6),
    Binding::new(
        Cmd::Quit,
        &[c('c')],
        "Ctrl-C",
        Group::Quit.title(),
        "Quit, also while typing a filter",
    )
    .ctrl(),
];

/// The command a key runs. A Ctrl key with no Ctrl binding falls back to the
/// plain binding, as the handler always has.
pub fn lookup(code: KeyCode, ctrl: bool) -> Option<Cmd> {
    keys::lookup(BINDINGS, code, ctrl)
}

const GROUPS: [&str; 7] = [
    Group::Navigation.title(),
    Group::Periods.title(),
    Group::Views.title(),
    Group::Sorting.title(),
    Group::Filtering.title(),
    Group::Refresh.title(),
    Group::Quit.title(),
];

/// The marks the tables use, which no key triggers.
const MARKS: [HelpLine; 2] = [
    HelpLine::Heading("Marks"),
    HelpLine::Key {
        shown: "~",
        text: "Count only, from the session history",
        panels: "",
    },
];

/// The help window's lines, grouped, built from `BINDINGS`, then the marks.
pub fn help_lines() -> Vec<HelpLine> {
    keys::help_lines(BINDINGS, &GROUPS, &MARKS)
}

/// The footer hints in the order they are shown.
pub fn footer_hints() -> Vec<Hint> {
    keys::footer_hints(BINDINGS)
}
