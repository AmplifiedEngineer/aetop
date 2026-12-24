// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The setup wizard a terminal gets from `aetop setup`: choose the parts,
//! confirm the files they change, watch them apply, then read the result.
//! Every part is applied with its default answers, which never replace an
//! endpoint or a program you set.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};
use ratatui::{DefaultTerminal, Frame};

use super::cmd::{apply_harness, install_daemon, DaemonResult, Machine};
use super::manifest::Setup;
use crate::harness::{claude_code, codex};
use crate::service;
use crate::util::command::CommandRunner;

const TITLE: &str = "aetop setup";
const STEPS: usize = 3;
const COLUMN_GAP: usize = 2;
const LIST_WIDTH: u16 = 28;
const KEY_WAIT: Duration = Duration::from_millis(200);
const MANIFEST_NOTE: &str = "~/.ae/aetop/setup.json";
const UNDO_COMMAND: &str = "aetop uninstall";
const NEXT_LINE: &str = "Open aetop to see your data.";
const CHECK_LINE: &str = "aetop status";
const NO_PART: &str = "Choose at least one part.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartId {
    Claude,
    Codex,
    Daemon,
}

/// One thing setup can do, with what the detail pane says about it.
#[derive(Debug, Clone)]
pub struct Part {
    pub id: PartId,
    pub title: &'static str,
    pub about: &'static str,
    /// The file the part changes, as shown on the Choose and Confirm screens.
    pub edits: String,
    pub note: &'static str,
}

/// The parts for a home folder. `service_file` is where the background
/// service would live, or `None` when this machine cannot run one.
pub fn parts(service_file: Option<String>) -> Vec<Part> {
    vec![
        Part {
            id: PartId::Claude,
            title: "Claude Code",
            about: "Sends telemetry to aetop and adds the session hooks that start the collector.",
            edits: "~/.claude/settings.json".to_string(),
            note: "telemetry settings, session hooks (backup first)",
        },
        Part {
            id: PartId::Codex,
            title: "Codex",
            about: "Adds the notify program, so Codex turns reach aetop.",
            edits: "~/.codex/config.toml".to_string(),
            note: "the notify program (backup first)",
        },
        Part {
            id: PartId::Daemon,
            title: "Background service",
            about: "Keeps collecting after you close aetop, so it opens with current data. Starts at login.",
            edits: service_file.unwrap_or_else(|| "not available on this machine".to_string()),
            note: "login service",
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Choose,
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
pub enum Step {
    Stay,
    Quit,
    Apply,
}

pub struct Wizard {
    parts: Vec<Part>,
    on: Vec<bool>,
    cursor: usize,
    screen: Screen,
    apply_focus: bool,
    marks: Vec<Mark>,
    show_undo: bool,
    note: Option<&'static str>,
}

impl Wizard {
    /// Every part starts on, except one this machine cannot run.
    pub fn new(parts: Vec<Part>, daemon_available: bool) -> Self {
        let on = parts
            .iter()
            .map(|part| part.id != PartId::Daemon || daemon_available)
            .collect();
        let marks = vec![Mark::Waiting; parts.len()];
        Self {
            parts,
            on,
            cursor: 0,
            screen: Screen::Choose,
            apply_focus: true,
            marks,
            show_undo: false,
            note: None,
        }
    }

    fn chosen(&self) -> Vec<usize> {
        (0..self.parts.len()).filter(|i| self.on[*i]).collect()
    }

    pub fn key(&mut self, code: KeyCode) -> Step {
        self.note = None;
        match self.screen {
            Screen::Choose => self.key_choose(code),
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
                    self.screen = Screen::Confirm;
                    self.apply_focus = true;
                }
            }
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
            Screen::Confirm => (2, "Confirm"),
            Screen::Apply => (3, "Apply"),
            Screen::Done => (STEPS, "Done"),
        }
    }

    /// The lines the wizard prints after it closes, so the result stays in
    /// the terminal's scrollback.
    pub fn summary(&self) -> String {
        let mut lines = Vec::new();
        for (part, mark) in self.parts.iter().zip(&self.marks) {
            let text = match mark {
                Mark::Done(text) | Mark::Warn(text) => text.as_str(),
                Mark::Skipped => "left as it was",
                Mark::Waiting | Mark::Running => "not applied",
            };
            lines.push(format!("{}: {text}", part.title));
        }
        lines.join("\n")
    }

    pub fn draw(&self, frame: &mut Frame<'_>) {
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
        let default = if part.id == PartId::Daemon && part.edits.starts_with("not available") {
            "off"
        } else {
            "on"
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
                Span::styled(UNDO_COMMAND, key_style()),
            ]),
        ])
        .wrap(Wrap { trim: false })
        .block(Block::default().borders(Borders::LEFT))
        .render(detail, buf);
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
                Span::styled("~ ", ok()),
                Span::raw(format!("{:<column$}", part.edits)),
                Span::styled(part.note, dim()),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled("+ ", ok()),
            Span::raw(format!("{MANIFEST_NOTE:<column$}")),
            Span::styled("what to put back on uninstall", dim()),
        ]));
        lines.push(Line::raw(""));
        let button = |label: &'static str, focused: bool| {
            if focused {
                Span::styled(
                    format!(" {label} "),
                    accent().add_modifier(Modifier::REVERSED),
                )
            } else {
                Span::styled(format!(" {label} "), dim())
            }
        };
        lines.push(Line::from(vec![
            button("Apply", self.apply_focus),
            Span::raw("  "),
            button("Back", !self.apply_focus),
        ]));
        Paragraph::new(lines).render(area, buf);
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
        }
        Paragraph::new(lines).render(area, buf);
    }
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
fn shown(home: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |rest| format!("~/{}", rest.display()),
    )
}

/// Runs the wizard in this terminal and returns the lines to print after it.
pub fn run<R: CommandRunner>(machine: &Machine<'_, R>) -> Result<String, String> {
    let kind = service::detect(machine.runner);
    let file = kind
        .as_ref()
        .ok()
        .map(|kind| shown(machine.home, &service::unit_path(machine.home, *kind)));
    let mut wizard = Wizard::new(parts(file), kind.is_ok());
    crate::say::hold();
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut wizard, machine);
    ratatui::restore();
    crate::say::release();
    result.map_err(|e| format!("terminal error: {e}"))?;
    Ok(wizard.summary())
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
        wizard.marks[i] = apply_part(wizard.parts[i].id, machine, &mut setup);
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

fn apply_part<R: CommandRunner>(id: PartId, machine: &Machine<'_, R>, setup: &mut Setup) -> Mark {
    let harness = |id: &str, setup: &mut Setup| match apply_harness(id, setup) {
        Ok(_) => Mark::Done("set up".to_string()),
        Err(why) => Mark::Warn(why),
    };
    match id {
        PartId::Claude => harness(claude_code::ID, setup),
        PartId::Codex => harness(codex::ID, setup),
        PartId::Daemon => match install_daemon(machine, setup) {
            (DaemonResult::Started(_), None) => Mark::Done("started, runs at login".to_string()),
            (DaemonResult::Started(_), Some(why)) => Mark::Warn(why),
            (DaemonResult::Skipped(why), _) => Mark::Warn(format!("skipped: {why}")),
            (DaemonResult::Failed(why), _) => Mark::Warn(format!("not started: {why}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: u16 = 100;
    const HEIGHT: u16 = 14;

    fn wizard(daemon_available: bool) -> Wizard {
        Wizard::new(
            parts(daemon_available.then(|| "~/Library/LaunchAgents/x.plist".to_string())),
            daemon_available,
        )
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
    fn every_part_starts_on_and_the_first_screen_says_step_one() {
        let text = screen(&wizard(true));

        assert!(text.contains("Step 1 of 3  Choose"), "{text}");
        assert!(text.contains("> [x] Claude Code"), "{text}");
        assert!(text.contains("[x] Codex"), "{text}");
        assert!(text.contains("[x] Background service"), "{text}");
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
        assert_eq!(w.key(KeyCode::Enter), Step::Quit);
    }

    #[test]
    fn q_quits_from_the_choose_screen() {
        assert_eq!(wizard(true).key(KeyCode::Char('q')), Step::Quit);
    }
}
