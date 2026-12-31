// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The setup wizard a terminal gets from `aetop setup`: choose the parts, say
//! whether to overwrite telemetry that goes elsewhere, confirm the files they
//! change, watch them apply, then read the result. Every other question takes
//! its default answer.

use std::path::{Path, PathBuf};
use std::time::Duration;

use aekit::tui::ratatui::buffer::Buffer;
use aekit::tui::ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use aekit::tui::ratatui::layout::{Constraint, Layout, Rect};
use aekit::tui::ratatui::style::{Color, Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};
use aekit::tui::ratatui::{DefaultTerminal, Frame};

mod sync_form;

use super::cmd::{apply_harness, change_note, install_daemon, DaemonResult, Machine};
use super::manifest::Setup;
use super::{overwrite_question, HarnessSetup};
use crate::harness::claude_code::{self, setup::ClaudeCodeSetup};
use crate::harness::codex::{self, setup::CodexSetup};
use crate::run::Paths;
use crate::service;
use crate::sync_cmd::{self, SyncChoice};
use crate::util::command::CommandRunner;
use sync_form::{Answer, SyncForm};

const TITLE: &str = "AE Agent Budget Dashboard setup";
const STEPS: usize = 3;
const COLUMN_GAP: usize = 2;
const LIST_WIDTH: u16 = 28;
const KEY_WAIT: Duration = Duration::from_millis(200);
const MANIFEST_NOTE: &str = "~/.ae/aetop/setup.json";
const UNDO_COMMAND: &str = "aetop uninstall";
const UNDO_SYNC: &str = "aetop sync disable";
const CONFIG_NOTE: &str = "~/.ae/aetop/config.json";
const NEXT_LINE: &str = "Run aetop to open AE Agent Budget Dashboard.";
const CHECK_LINE: &str = "aetop status";
const NO_PART: &str = "Choose at least one part.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartId {
    Claude,
    Codex,
    Daemon,
    Sync,
}

impl PartId {
    /// The harness this part sets up, `None` for the other parts.
    fn harness(self) -> Option<(&'static str, &'static dyn HarnessSetup)> {
        match self {
            Self::Claude => Some((claude_code::ID, &ClaudeCodeSetup)),
            Self::Codex => Some((codex::ID, &CodexSetup)),
            Self::Daemon | Self::Sync => None,
        }
    }

    /// Only sync waits to be asked for: it is the one part that sends usage
    /// off this machine.
    fn starts_on(self, daemon_available: bool) -> bool {
        match self {
            Self::Claude | Self::Codex => true,
            Self::Daemon => daemon_available,
            Self::Sync => false,
        }
    }

    fn undo(self) -> &'static str {
        match self {
            Self::Sync => UNDO_SYNC,
            _ => UNDO_COMMAND,
        }
    }
}

/// One thing setup can do, with what the detail pane says about it.
#[derive(Debug, Clone)]
pub struct Part {
    pub id: PartId,
    pub title: &'static str,
    pub about: &'static str,
    /// The file the part changes, as shown on the Choose and Confirm screens.
    pub edits: String,
    /// Whether that file is there already.
    pub exists: bool,
    /// The harness's telemetry that aetop did not set.
    pub own_telemetry: Option<String>,
    /// Whether to overwrite `own_telemetry`.
    pub overwrite: bool,
}

impl Part {
    fn note(&self) -> String {
        match self.id.harness() {
            Some((id, _)) => format!(
                "{} (backup first)",
                change_note(id, self.own_telemetry.as_deref(), self.overwrite)
            ),
            None if self.id == PartId::Sync => "sync settings, and the token beside it".to_string(),
            None => "login service".to_string(),
        }
    }
}

/// The parts for the home folder of `setup`. `service_file` is where the
/// background service would live, or `None` when this machine cannot run one.
pub fn parts(setup: &Setup, service_file: Option<String>) -> Vec<Part> {
    let home = setup.home();
    let part = |id: PartId, title, about, edits: String| Part {
        id,
        title,
        about,
        exists: exists(home, &edits),
        edits,
        // A file that does not read is reported when the part is applied.
        own_telemetry: id
            .harness()
            .and_then(|(_, harness)| harness.own_telemetry(setup).ok().flatten()),
        overwrite: true,
    };
    vec![
        part(
            PartId::Claude,
            "Claude Code",
            "Sends telemetry to AE Agent Budget Dashboard and adds the session hooks that start the collector.",
            ClaudeCodeSetup.file(home),
        ),
        part(
            PartId::Codex,
            "Codex",
            "Sends telemetry to AE Agent Budget Dashboard, and adds the notify program. A program you already have still runs.",
            CodexSetup.file(home),
        ),
        part(
            PartId::Daemon,
            "Background service",
            "Keeps collecting while AE Agent Budget Dashboard is closed, so it opens with current data. Starts at login.",
            service_file.unwrap_or_else(|| "not available on this machine".to_string()),
        ),
        part(
            PartId::Sync,
            "Sync",
            "Adds up the usage of all your machines through a Turso database you own. Leave it off for one machine.",
            CONFIG_NOTE.to_string(),
        ),
    ]
}

/// Whether a file written with a leading `~/` or in full is there.
fn exists(home: &Path, shown: &str) -> bool {
    shown
        .strip_prefix("~/")
        .map_or_else(|| PathBuf::from(shown), |below| home.join(below))
        .exists()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Choose,
    /// Asks about the telemetry of the part at this index.
    Telemetry(usize),
    Sync,
    Confirm,
    Apply,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mark {
    Waiting,
    Running,
    Done(String),
    Warn(String),
    Skipped,
}

/// What a key asks the loop to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Stay,
    Quit,
    /// Test the database of the sync form.
    TestSync,
    Apply,
}

struct Wizard {
    parts: Vec<Part>,
    on: Vec<bool>,
    sync: SyncForm,
    cursor: usize,
    screen: Screen,
    apply_focus: bool,
    marks: Vec<Mark>,
    /// What setup left alone or overwrote, shown under the results.
    notes: Vec<String>,
    manifest_exists: bool,
    show_undo: bool,
    note: Option<&'static str>,
}

impl Wizard {
    /// Every part starts on, except sync and one this machine cannot run.
    fn new(
        parts: Vec<Part>,
        sync: SyncForm,
        daemon_available: bool,
        manifest_exists: bool,
    ) -> Self {
        let on = parts
            .iter()
            .map(|part| part.id.starts_on(daemon_available))
            .collect();
        let marks = vec![Mark::Waiting; parts.len()];
        Self {
            parts,
            on,
            sync,
            cursor: 0,
            screen: Screen::Choose,
            apply_focus: true,
            marks,
            notes: Vec::new(),
            manifest_exists,
            show_undo: false,
            note: None,
        }
    }

    fn chosen(&self) -> Vec<usize> {
        (0..self.parts.len()).filter(|i| self.on[*i]).collect()
    }

    /// The question about the first chosen part at `from` or later that has
    /// telemetry of its own, then the sync form, else the Confirm screen.
    fn ask_from(&mut self, from: usize) {
        self.screen = self
            .chosen()
            .into_iter()
            .find(|i| *i >= from && self.parts[*i].own_telemetry.is_some())
            .map_or_else(|| self.after_telemetry(), Screen::Telemetry);
        self.apply_focus = true;
    }

    fn after_telemetry(&self) -> Screen {
        let sync = |i: &usize| self.parts[*i].id == PartId::Sync;
        if self.chosen().iter().any(sync) {
            Screen::Sync
        } else {
            Screen::Confirm
        }
    }

    fn key_sync(&mut self, code: KeyCode) -> Step {
        match self.sync.key(code) {
            Answer::Stay => {}
            Answer::Back => self.screen = Screen::Choose,
            Answer::Test => return Step::TestSync,
        }
        Step::Stay
    }

    fn sync_tested(&mut self, result: Result<(), String>) {
        if self.sync.tested(result) {
            self.screen = Screen::Confirm;
            self.apply_focus = true;
        }
    }

    fn key(&mut self, code: KeyCode) -> Step {
        self.note = None;
        match self.screen {
            Screen::Choose => self.key_choose(code),
            Screen::Telemetry(part) => self.key_telemetry(part, code),
            Screen::Sync => self.key_sync(code),
            Screen::Confirm => self.key_confirm(code),
            Screen::Apply => Step::Stay,
            Screen::Done => match code {
                KeyCode::Char('u') => {
                    self.show_undo = !self.show_undo;
                    Step::Stay
                }
                KeyCode::Enter | KeyCode::Char('q') | KeyCode::Esc => Step::Quit,
                _ => Step::Stay,
            },
        }
    }

    fn key_choose(&mut self, code: KeyCode) -> Step {
        let last = self.parts.len() - 1;
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(last),
            KeyCode::Char(' ') => self.on[self.cursor] = !self.on[self.cursor],
            KeyCode::Enter => {
                if self.chosen().is_empty() {
                    self.note = Some(NO_PART);
                } else {
                    self.ask_from(0);
                }
            }
            KeyCode::Char('q') | KeyCode::Esc => return Step::Quit,
            _ => {}
        }
        Step::Stay
    }

    fn key_telemetry(&mut self, part: usize, code: KeyCode) -> Step {
        match code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                self.parts[part].overwrite = !self.parts[part].overwrite;
            }
            KeyCode::Enter => self.ask_from(part + 1),
            KeyCode::Char('b') => self.screen = Screen::Choose,
            KeyCode::Char('q') | KeyCode::Esc => return Step::Quit,
            _ => {}
        }
        Step::Stay
    }

    fn key_confirm(&mut self, code: KeyCode) -> Step {
        match code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => self.apply_focus = !self.apply_focus,
            KeyCode::Char('b') => self.screen = Screen::Choose,
            KeyCode::Enter if self.apply_focus => {
                self.screen = Screen::Apply;
                return Step::Apply;
            }
            KeyCode::Enter => self.screen = Screen::Choose,
            KeyCode::Char('q') | KeyCode::Esc => return Step::Quit,
            _ => {}
        }
        Step::Stay
    }

    fn step_label(&self) -> (usize, &'static str) {
        match self.screen {
            Screen::Choose => (1, "Choose"),
            Screen::Telemetry(_) => (1, "Telemetry"),
            Screen::Sync => (1, "Sync"),
            Screen::Confirm => (2, "Confirm"),
            Screen::Apply => (3, "Apply"),
            Screen::Done => (STEPS, "Done"),
        }
    }

    /// The lines the wizard prints after it closes, so the result stays in
    /// the terminal's scrollback.
    fn summary(&self) -> String {
        let mut lines = Vec::new();
        for (part, mark) in self.parts.iter().zip(&self.marks) {
            let text = match mark {
                Mark::Done(text) | Mark::Warn(text) => text.as_str(),
                Mark::Skipped => "left as it was",
                Mark::Waiting | Mark::Running => "not applied",
            };
            lines.push(format!("{}: {text}", part.title));
        }
        lines.extend(self.notes.iter().cloned());
        let harness_set_up = self
            .parts
            .iter()
            .zip(&self.marks)
            .any(|(part, mark)| part.id.harness().is_some() && matches!(mark, Mark::Done(_)));
        if harness_set_up {
            lines.push(super::RESTART_HINT.to_string());
        }
        lines.join("\n")
    }

    fn draw(&self, frame: &mut Frame<'_>) {
        self.render(frame.area(), frame.buffer_mut());
    }

    fn render(&self, area: Rect, buf: &mut Buffer) {
        let (n, name) = self.step_label();
        let right = if self.screen == Screen::Done {
            name.to_string()
        } else {
            format!("Step {n} of {STEPS}  {name}")
        };
        let [head, body, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .areas(area);
        let width = usize::from(head.width);
        let gap = width.saturating_sub(TITLE.len() + right.chars().count());
        Paragraph::new(Line::from(vec![
            Span::styled(TITLE, accent().add_modifier(Modifier::BOLD)),
            Span::raw(" ".repeat(gap)),
            Span::styled(right, dim()),
        ]))
        .block(Block::default().borders(Borders::BOTTOM))
        .render(head, buf);
        match self.screen {
            Screen::Choose => self.render_choose(body, buf),
            Screen::Telemetry(part) => self.render_telemetry(&self.parts[part], body, buf),
            Screen::Sync => Paragraph::new(self.sync.lines())
                .wrap(Wrap { trim: false })
                .render(body, buf),
            Screen::Confirm => self.render_confirm(body, buf),
            Screen::Apply => self.render_apply(body, buf),
            Screen::Done => self.render_done(body, buf),
        }
        Paragraph::new(self.footer())
            .block(Block::default().borders(Borders::TOP))
            .render(foot, buf);
    }

    fn footer(&self) -> Line<'static> {
        let keys: &[(&str, &str)] = match self.screen {
            Screen::Choose => &[
                ("up/down", "move"),
                ("space", "toggle"),
                ("enter", "continue"),
                ("q", "quit"),
            ],
            Screen::Telemetry(_) => &[
                ("left/right", "choose"),
                ("enter", "select"),
                ("b", "back"),
                ("q", "quit"),
            ],
            Screen::Sync => &[
                ("up/down", "move"),
                ("space", "toggle an account"),
                ("enter", "test and continue"),
                ("esc", "back"),
            ],
            Screen::Confirm => &[("enter", "select"), ("b", "back"), ("q", "quit")],
            Screen::Apply => &[("wait", "applying")],
            Screen::Done => &[("u", "how to undo"), ("enter", "exit")],
        };
        let mut spans = Vec::new();
        for (key, what) in keys {
            spans.push(Span::styled((*key).to_string(), key_style()));
            spans.push(Span::styled(format!(" {what}   "), dim()));
        }
        if let Some(note) = self.note {
            spans.push(Span::styled(note, warn()));
        }
        Line::from(spans)
    }

    fn render_choose(&self, area: Rect, buf: &mut Buffer) {
        let [list, detail] =
            Layout::horizontal([Constraint::Length(LIST_WIDTH), Constraint::Min(10)]).areas(area);
        let rows: Vec<Line<'_>> = self
            .parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let box_ = if self.on[i] { "[x]" } else { "[ ]" };
                let pointer = if i == self.cursor { "> " } else { "  " };
                let style = if i == self.cursor {
                    Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::from(vec![
                    Span::raw(pointer),
                    Span::styled(box_, ok()),
                    Span::styled(format!(" {}", part.title), style),
                ])
            })
            .collect();
        Paragraph::new(rows).render(list, buf);
        let part = &self.parts[self.cursor];
        let available = !part.edits.starts_with("not available");
        let default = if part.id.starts_on(available) {
            "on"
        } else {
            "off"
        };
        Paragraph::new(vec![
            Line::from(Span::styled(
                part.title,
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::raw(part.about),
            Line::raw(""),
            Line::from(vec![
                Span::styled("Default ", dim()),
                Span::styled(default, ok()),
            ]),
            Line::from(vec![
                Span::styled("Edits   ", dim()),
                Span::raw(part.edits.clone()),
            ]),
            Line::from(vec![
                Span::styled("Undo    ", dim()),
                Span::styled(part.id.undo(), key_style()),
            ]),
        ])
        .wrap(Wrap { trim: false })
        .block(Block::default().borders(Borders::LEFT))
        .render(detail, buf);
    }

    fn render_telemetry(&self, part: &Part, area: Rect, buf: &mut Buffer) {
        let own = part.own_telemetry.as_deref().unwrap_or_default();
        Paragraph::new(vec![
            Line::from(Span::styled(
                format!("Overwrite {} telemetry?", part.title),
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
            Line::raw(overwrite_question(part.title, own)),
            Line::raw(""),
            buttons("Overwrite", "Keep", part.overwrite),
        ])
        .wrap(Wrap { trim: false })
        .render(area, buf);
    }

    fn render_confirm(&self, area: Rect, buf: &mut Buffer) {
        let mut lines = vec![
            Line::from(Span::styled(
                "Setup will change these files",
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::raw(""),
        ];
        let column = self
            .chosen()
            .iter()
            .map(|i| self.parts[*i].edits.chars().count())
            .chain([MANIFEST_NOTE.len()])
            .max()
            .unwrap_or(0)
            + COLUMN_GAP;
        for i in self.chosen() {
            let part = &self.parts[i];
            lines.push(Line::from(vec![
                Span::styled(change_sign(part.exists), ok()),
                Span::raw(format!("{:<column$}", part.edits)),
                Span::styled(part.note(), dim()),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled(change_sign(self.manifest_exists), ok()),
            Span::raw(format!("{MANIFEST_NOTE:<column$}")),
            Span::styled("what to put back on uninstall", dim()),
        ]));
        lines.push(Line::raw(""));
        lines.push(buttons("Apply", "Back", self.apply_focus));
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn glyph(mark: &Mark) -> Span<'static> {
        match mark {
            Mark::Done(_) => Span::styled("\u{2714}", ok()),
            Mark::Warn(_) => Span::styled("!", warn()),
            Mark::Running => Span::styled("*", accent()),
            Mark::Skipped => Span::styled("=", dim()),
            Mark::Waiting => Span::styled(".", dim()),
        }
    }

    fn mark_text(mark: &Mark) -> &str {
        match mark {
            Mark::Done(text) | Mark::Warn(text) => text,
            Mark::Running => "applying",
            Mark::Skipped => "left as it was",
            Mark::Waiting => "waiting",
        }
    }

    fn result_lines(&self) -> Vec<Line<'static>> {
        self.parts
            .iter()
            .zip(&self.marks)
            .map(|(part, mark)| {
                Line::from(vec![
                    Self::glyph(mark),
                    Span::raw(format!(" {:<22}", part.title)),
                    Span::styled(Self::mark_text(mark).to_string(), dim()),
                ])
            })
            .collect()
    }

    fn render_apply(&self, area: Rect, buf: &mut Buffer) {
        let mut lines = self.result_lines();
        let total = self.chosen().len();
        let done = self
            .marks
            .iter()
            .filter(|m| matches!(m, Mark::Done(_) | Mark::Warn(_)))
            .count();
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("{done} of {total} done"),
            dim(),
        )));
        Paragraph::new(lines).render(area, buf);
    }

    fn render_done(&self, area: Rect, buf: &mut Buffer) {
        let mut lines = self.result_lines();
        if !self.notes.is_empty() {
            lines.push(Line::raw(""));
            lines.extend(self.notes.iter().map(|note| Line::raw(note.clone())));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![
            Span::styled("Next   ", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(NEXT_LINE),
        ]));
        lines.push(Line::from(vec![
            Span::styled("Check  ", Style::default().add_modifier(Modifier::BOLD)),
            Span::styled(CHECK_LINE, key_style()),
        ]));
        if self.show_undo {
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled("Undo   ", Style::default().add_modifier(Modifier::BOLD)),
                Span::styled(UNDO_COMMAND, key_style()),
                Span::styled(" puts every change back", dim()),
            ]));
            let synced = self.parts.iter().zip(&self.marks);
            if synced
                .into_iter()
                .any(|(part, mark)| part.id == PartId::Sync && matches!(mark, Mark::Done(_)))
            {
                lines.push(Line::from(vec![
                    Span::raw("       "),
                    Span::styled(UNDO_SYNC, key_style()),
                    Span::styled(" turns sync off", dim()),
                ]));
            }
        }
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }
}

/// `+` for a file setup creates, `~` for one it changes.
fn change_sign(exists: bool) -> &'static str {
    if exists {
        "~ "
    } else {
        "+ "
    }
}

fn buttons(first: &str, second: &str, first_focused: bool) -> Line<'static> {
    let button = |label: &str, focused: bool| {
        let style = if focused {
            accent().add_modifier(Modifier::REVERSED)
        } else {
            dim()
        };
        Span::styled(format!(" {label} "), style)
    };
    Line::from(vec![
        button(first, first_focused),
        Span::raw("  "),
        button(second, !first_focused),
    ])
}

fn accent() -> Style {
    Style::default().fg(Color::Magenta)
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn ok() -> Style {
    Style::default().fg(Color::Green)
}

fn warn() -> Style {
    Style::default().fg(Color::Yellow)
}

fn key_style() -> Style {
    Style::default().fg(Color::Cyan)
}

/// A path with the home folder written as `~`.
fn shown(home: &Path, path: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |rest| format!("~/{}", crate::util::paths::slash_path(rest)),
    )
}

/// Runs the wizard in this terminal and returns the lines to print after it.
pub fn run<R: CommandRunner>(machine: &Machine<'_, R>) -> Result<String, String> {
    let kind = service::detect(machine.runner);
    let file = kind
        .as_ref()
        .ok()
        .map(|kind| shown(machine.home, &service::unit_path(machine.home, *kind)));
    let setup = Setup::open(machine.home, machine.clock.clone())?;
    let mut wizard = Wizard::new(
        parts(&setup, file),
        sync_form(&Paths::from_home(machine.home))?,
        kind.is_ok(),
        Setup::manifest_path(machine.home).exists(),
    );
    crate::say::hold();
    let mut terminal = aekit::tui::ratatui::init();
    let result = event_loop(&mut terminal, &mut wizard, machine);
    aekit::tui::ratatui::restore();
    crate::say::release();
    result.map_err(|e| format!("terminal error: {e}"))?;
    Ok(wizard.summary())
}

/// The sync form for this machine: the settings in use, and the accounts that
/// have usage. Without a database there is no account to choose yet.
fn sync_form(paths: &Paths) -> Result<SyncForm, String> {
    let accounts = match crate::db::open_existing_db(&paths.db) {
        Ok(conn) => crate::account_store::accounts(&conn)?,
        Err(_) => Vec::new(),
    };
    let named = accounts.into_iter().filter(|a| !a.key.is_empty());
    Ok(SyncForm::new(
        SyncChoice::current(&paths.home)?,
        named.map(|a| (a.key, a.name)).collect(),
        sync_cmd::known_token(paths).is_some(),
    ))
}

fn event_loop<R: CommandRunner>(
    terminal: &mut DefaultTerminal,
    wizard: &mut Wizard,
    machine: &Machine<'_, R>,
) -> std::io::Result<()> {
    loop {
        terminal.draw(|frame| wizard.draw(frame))?;
        if !event::poll(KEY_WAIT)? {
            continue;
        }
        let Event::Key(KeyEvent {
            code,
            kind,
            modifiers,
            ..
        }) = event::read()?
        else {
            continue;
        };
        if kind != KeyEventKind::Press {
            continue;
        }
        if is_interrupt(code, modifiers) {
            return Ok(());
        }
        match wizard.key(code) {
            Step::Stay => {}
            Step::Quit => return Ok(()),
            Step::TestSync => {
                terminal.draw(|frame| wizard.draw(frame))?;
                let paths = Paths::from_home(machine.home);
                wizard.sync_tested(sync_cmd::test_choice(&paths, &wizard.sync.choice()));
            }
            Step::Apply => {
                apply_all(terminal, wizard, machine)?;
                wizard.screen = Screen::Done;
            }
        }
    }
}

fn apply_all<R: CommandRunner>(
    terminal: &mut DefaultTerminal,
    wizard: &mut Wizard,
    machine: &Machine<'_, R>,
) -> std::io::Result<()> {
    let mut setup = match Setup::open(machine.home, machine.clock.clone()) {
        Ok(setup) => setup,
        Err(why) => {
            for i in wizard.chosen() {
                wizard.marks[i] = Mark::Warn(why.clone());
            }
            return Ok(());
        }
    };
    for i in 0..wizard.parts.len() {
        if !wizard.on[i] {
            wizard.marks[i] = Mark::Skipped;
            continue;
        }
        if interrupted()? {
            wizard.marks[i] = Mark::Skipped;
            continue;
        }
        wizard.marks[i] = Mark::Running;
        terminal.draw(|frame| wizard.draw(frame))?;
        let (mark, notes) = if wizard.parts[i].id == PartId::Sync {
            (apply_sync(machine.home, &wizard.sync.choice()), Vec::new())
        } else {
            apply_part(&wizard.parts[i], machine, &mut setup)
        };
        wizard.marks[i] = mark;
        wizard.notes.extend(notes);
    }
    terminal.draw(|frame| wizard.draw(frame))?;
    Ok(())
}

fn is_interrupt(code: KeyCode, modifiers: KeyModifiers) -> bool {
    code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL)
}

/// Whether Ctrl-C is waiting in the input. Other keys pressed while parts
/// apply are dropped.
fn interrupted() -> std::io::Result<bool> {
    while event::poll(Duration::ZERO)? {
        if let Event::Key(KeyEvent {
            code,
            kind: KeyEventKind::Press,
            modifiers,
            ..
        }) = event::read()?
        {
            if is_interrupt(code, modifiers) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn apply_sync(home: &Path, choice: &SyncChoice) -> Mark {
    let paths = Paths::from_home(home);
    match sync_cmd::enable_choice(&paths, choice, &sync_cmd::remote_transport) {
        Ok(()) => Mark::Done("on, the background service sends and receives".to_string()),
        Err(why) => Mark::Warn(format!("not turned on: {why}")),
    }
}

fn apply_part<R: CommandRunner>(
    part: &Part,
    machine: &Machine<'_, R>,
    setup: &mut Setup,
) -> (Mark, Vec<String>) {
    if let Some((_, harness)) = part.id.harness() {
        return match apply_harness(harness, setup, part.overwrite) {
            Ok(notes) => (Mark::Done(done_text(part).to_string()), notes),
            Err(why) => (Mark::Warn(why), Vec::new()),
        };
    }
    let mark = match install_daemon(machine, setup) {
        (DaemonResult::Started(_), None) => Mark::Done("started, runs at login".to_string()),
        (DaemonResult::Started(_), Some(why)) => Mark::Warn(why),
        (DaemonResult::Skipped(why), _) => Mark::Warn(format!("skipped: {why}")),
        (DaemonResult::Failed(why), _) => Mark::Warn(format!("not started: {why}")),
    };
    (mark, Vec::new())
}

fn done_text(part: &Part) -> &'static str {
    match (&part.own_telemetry, part.overwrite) {
        (None, _) => "set up, telemetry enabled",
        (Some(_), true) => "set up, telemetry overwritten",
        (Some(_), false) => "set up, your telemetry kept",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::testing::{put, scratch_home, seed_collector_state};
    use crate::util::time::SharedClock;

    const WIDTH: u16 = 100;
    const HEIGHT: u16 = 18;

    fn wizard(daemon_available: bool) -> Wizard {
        wizard_on(&scratch_home("wizard"), daemon_available)
    }

    fn open(home: &Path) -> Setup {
        Setup::open(home, SharedClock::Fixed(1_765_000_000)).expect("open the manifest")
    }

    fn wizard_on(home: &Path, daemon_available: bool) -> Wizard {
        let service = daemon_available.then(|| "~/Library/LaunchAgents/x.plist".to_string());
        let account = ("a".to_string(), "work".to_string());
        let sync = SyncForm::new(SyncChoice::default(), vec![account], false);
        Wizard::new(parts(&open(home), service), sync, daemon_available, false)
    }

    const OWN_ENDPOINT: &str = "https://otel.example.com:4318";
    const SETTINGS: &str = ".claude/settings.json";

    /// A home whose Claude Code telemetry goes to the user's own collector.
    fn home_with_own_telemetry(tag: &str) -> PathBuf {
        let home = scratch_home(tag);
        seed_collector_state(&home, 47_411, "aetop-test-token");
        put(
            &home,
            SETTINGS,
            &serde_json::json!({"env": {"OTEL_EXPORTER_OTLP_ENDPOINT": OWN_ENDPOINT}}).to_string(),
        );
        home
    }

    #[test]
    fn telemetry_that_goes_elsewhere_gets_an_overwrite_question_with_yes_focused() {
        let mut w = wizard_on(&home_with_own_telemetry("wizard-own"), true);

        w.key(KeyCode::Enter);
        let question = screen(&w);
        w.key(KeyCode::Enter);
        let confirm = screen(&w);

        assert!(
            question.contains("Overwrite Claude Code telemetry?"),
            "{question}"
        );
        assert!(question.contains(OWN_ENDPOINT), "{question}");
        assert!(w.parts[0].overwrite);
        assert!(confirm.contains("Step 2 of 3  Confirm"), "{confirm}");
        assert!(confirm.contains("overwrite telemetry"), "{confirm}");
    }

    #[test]
    fn the_answer_decides_where_telemetry_goes_and_the_result_says_so() {
        for (keep, endpoint, result) in [
            (false, "http://127.0.0.1:47411", "telemetry overwritten"),
            (true, OWN_ENDPOINT, "your telemetry kept"),
        ] {
            let home = home_with_own_telemetry("wizard-apply");
            let mut w = wizard_on(&home, true);
            w.key(KeyCode::Enter);
            if keep {
                w.key(KeyCode::Right);
            }
            let (_, harness) = PartId::Claude.harness().expect("a harness");

            let notes = apply_harness(harness, &mut open(&home), w.parts[0].overwrite);

            let text = std::fs::read_to_string(home.join(SETTINGS)).expect("read");
            let settings: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(settings["env"]["OTEL_EXPORTER_OTLP_ENDPOINT"], endpoint);
            assert!(notes.expect("setup")[0].contains(OWN_ENDPOINT));
            assert!(done_text(&w.parts[0]).contains(result));
        }
    }

    #[test]
    fn with_no_telemetry_set_there_is_no_question_and_the_wording_is_add() {
        let mut w = wizard(true);

        w.key(KeyCode::Enter);
        let text = screen(&w);

        assert!(text.contains("Step 2 of 3  Confirm"), "{text}");
        assert!(text.contains("add telemetry settings"), "{text}");
        assert!(!text.to_lowercase().contains("overwrite"), "{text}");
    }

    #[test]
    fn a_part_that_is_off_gets_no_question() {
        let mut w = wizard_on(&home_with_own_telemetry("wizard-off"), true);

        w.key(KeyCode::Char(' '));
        w.key(KeyCode::Enter);

        assert!(screen(&w).contains("Step 2 of 3  Confirm"));
    }

    #[test]
    fn confirm_marks_a_new_file_with_a_plus_and_one_that_is_there_with_a_tilde() {
        let mut w = wizard_on(&home_with_own_telemetry("wizard-signs"), true);
        w.key(KeyCode::Enter);
        w.key(KeyCode::Enter);

        let text = screen(&w);

        assert!(text.contains("~ ~/.claude/settings.json"), "{text}");
        assert!(text.contains("+ ~/.codex/config.toml"), "{text}");
        assert!(text.contains("+ ~/Library/LaunchAgents/x.plist"), "{text}");
    }

    fn screen(wizard: &Wizard) -> String {
        let area = Rect::new(0, 0, WIDTH, HEIGHT);
        let mut buf = Buffer::empty(area);
        wizard.render(area, &mut buf);
        (0..HEIGHT)
            .map(|y| {
                (0..WIDTH)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn only_ctrl_c_interrupts() {
        assert!(is_interrupt(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(!is_interrupt(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!is_interrupt(KeyCode::Char('x'), KeyModifiers::CONTROL));
    }

    #[test]
    fn every_part_but_sync_starts_on_and_the_first_screen_says_step_one() {
        let text = screen(&wizard(true));

        assert!(text.contains("Step 1 of 3  Choose"), "{text}");
        assert!(text.contains("> [x] Claude Code"), "{text}");
        assert!(text.contains("[x] Codex"), "{text}");
        assert!(text.contains("[x] Background service"), "{text}");
        assert!(text.contains("[ ] Sync"), "{text}");
    }

    #[test]
    fn a_machine_without_a_service_manager_starts_with_the_service_off() {
        let text = screen(&wizard(false));

        assert!(text.contains("[ ] Background service"), "{text}");
    }

    #[test]
    fn space_toggles_the_part_under_the_cursor_and_the_pane_follows_it() {
        let mut w = wizard(true);

        w.key(KeyCode::Down);
        w.key(KeyCode::Char(' '));
        let text = screen(&w);

        assert!(text.contains("[ ] Codex"), "{text}");
        assert!(text.contains("~/.codex/config.toml"), "{text}");
    }

    #[test]
    fn enter_with_nothing_chosen_stays_and_says_so() {
        let mut w = wizard(true);
        for _ in 0..3 {
            w.key(KeyCode::Char(' '));
            w.key(KeyCode::Down);
        }

        let step = w.key(KeyCode::Enter);

        assert_eq!(step, Step::Stay);
        assert!(screen(&w).contains(NO_PART));
    }

    #[test]
    fn confirm_lists_only_the_chosen_files_and_apply_asks_the_loop_to_run() {
        let mut w = wizard(true);
        w.key(KeyCode::Down);
        w.key(KeyCode::Char(' '));
        w.key(KeyCode::Enter);

        let text = screen(&w);
        let step = w.key(KeyCode::Enter);

        assert!(text.contains("Step 2 of 3  Confirm"), "{text}");
        assert!(text.contains("~/.claude/settings.json"), "{text}");
        assert!(!text.contains("~/.codex/config.toml"), "{text}");
        assert!(text.contains(MANIFEST_NOTE), "{text}");
        assert_eq!(step, Step::Apply);
    }

    #[test]
    fn sync_asks_for_its_database_and_goes_on_only_after_the_test_passes() {
        // Arrange
        let mut w = wizard(true);
        for _ in 0..3 {
            w.key(KeyCode::Down);
        }
        w.key(KeyCode::Char(' '));
        w.key(KeyCode::Enter);
        let form = screen(&w);
        // Act
        w.key(KeyCode::Char('q'));
        w.key(KeyCode::Down);
        w.key(KeyCode::Char('t'));
        let step = w.key(KeyCode::Enter);
        w.sync_tested(Err("the token was refused".to_string()));
        let refused = screen(&w);
        w.sync_tested(Ok(()));
        let confirm = screen(&w);
        // Assert
        assert!(form.contains("Step 1 of 3  Sync"), "{form}");
        assert!(form.contains("[x] work"), "{form}");
        assert_eq!(step, Step::TestSync);
        assert!(refused.contains("the token was refused"), "{refused}");
        assert!(confirm.contains("Step 2 of 3  Confirm"), "{confirm}");
        assert!(confirm.contains(CONFIG_NOTE), "{confirm}");
    }

    #[test]
    fn back_returns_to_the_choices() {
        let mut w = wizard(true);
        w.key(KeyCode::Enter);

        w.key(KeyCode::Char('b'));

        assert!(screen(&w).contains("Step 1 of 3  Choose"));
    }

    #[test]
    fn the_done_screen_shows_each_result_and_the_undo_hint_on_demand() {
        let mut w = wizard(true);
        w.screen = Screen::Done;
        w.marks = vec![
            Mark::Done("set up".to_string()),
            Mark::Skipped,
            Mark::Warn("skipped: no systemd user session on this machine".to_string()),
            Mark::Done("on".to_string()),
        ];

        let before = screen(&w);
        w.key(KeyCode::Char('u'));
        let after = screen(&w);

        assert!(before.contains("set up"), "{before}");
        assert!(before.contains("left as it was"), "{before}");
        assert!(before.contains("! Background service"), "{before}");
        assert!(before.contains(NEXT_LINE), "{before}");
        assert!(!before.contains(UNDO_COMMAND));
        assert!(after.contains(UNDO_COMMAND), "{after}");
        assert!(after.contains(UNDO_SYNC), "{after}");
        assert_eq!(w.key(KeyCode::Enter), Step::Quit);
        assert!(w.summary().contains(crate::setup::RESTART_HINT));
        w.marks[0] = Mark::Skipped;
        assert!(!w.summary().contains(crate::setup::RESTART_HINT));
    }

    #[test]
    fn q_quits_from_the_choose_screen() {
        assert_eq!(wizard(true).key(KeyCode::Char('q')), Step::Quit);
    }
}
