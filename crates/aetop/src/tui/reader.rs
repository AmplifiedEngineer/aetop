// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The reader: the whole conversation of one session in a large window over
//! the dashboard. It reads the transcript on a thread of its own and changes nothing.

use super::frame::{self, Window};
use super::theme::Palette;
use crate::aggregate::date_key;
use crate::conversation::{Conversation, Entry, Speaker};
use crate::query::{clock, day_of, short_id, weekday};
use crate::run::Paths;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use std::sync::mpsc::{Receiver, TryRecvError};

/// The column the text starts at, after the time.
const INDENT: usize = 7;
/// Text wider than this is hard to read, so a wide screen keeps a margin.
const MAX_TEXT: usize = 110;
const TAB: &str = "    ";
/// The columns of the dashboard that stay in view on each side.
const SIDE: u16 = 2;
const KEYS: &[(&str, &str)] = &[
    ("\u{2191}/\u{2193}", "scroll"),
    ("space", "page"),
    ("n/N", "prompts"),
    ("t", "tools"),
    ("r", "reload"),
    ("esc", "back"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Close,
    Quit,
}

/// One row of the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RowKind {
    Day,
    /// The first row of a turn, with its time and who speaks.
    Head(Speaker),
    Text(Speaker),
    Blank,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    kind: RowKind,
    at: i64,
    text: String,
}

type Loaded = Result<Conversation, String>;

pub(super) struct Reader {
    paths: Paths,
    id: String,
    reply: Option<Receiver<Loaded>>,
    loaded: Option<Loaded>,
    rows: Vec<Row>,
    /// The width and the zone the rows were cut for.
    cut_for: Option<(usize, crate::tz::Zone)>,
    top: usize,
    /// The rows of text on the screen.
    page: usize,
    tools: bool,
}

/// The characters of `text` that are safe to print. A transcript may hold the
/// raw output of a program, and an escape sequence must not reach the terminal.
fn printable(text: &str) -> String {
    text.replace('\t', TAB)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// The columns a window holds on a screen of `area`.
fn content_width(area: Rect) -> u16 {
    let room = area.width.saturating_sub(frame::WINDOW_COLUMNS + 2 * SIDE);
    room.min((INDENT + MAX_TEXT) as u16)
}

fn width_of(text: &str) -> usize {
    Span::raw(text).width()
}

/// Cuts one line into rows of at most `width` columns, between words where it
/// can. A row keeps the indent of the line it comes from.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let line = printable(line);
    let indent: String = line.chars().take_while(|c| *c == ' ').collect();
    let indent = if indent.len() * 2 < width {
        indent
    } else {
        String::new()
    };
    let mut out = Vec::new();
    let mut row = String::new();
    let mut used = 0;
    for word in line.split_inclusive(' ') {
        let cells = width_of(word.trim_end());
        if used + cells > width && used > indent.len() {
            out.push(row.trim_end().to_string());
            row = indent.clone();
            used = indent.len();
        }
        if used + cells <= width {
            row.push_str(word);
            used += width_of(word);
            continue;
        }
        // A word longer than a row, such as a path or an address.
        for c in word.chars() {
            let cell = width_of(c.encode_utf8(&mut [0; 4]));
            if used + cell > width && used > 0 {
                out.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(c);
            used += cell;
        }
    }
    out.push(row.trim_end().to_string());
    out
}

fn day_text(at: i64) -> String {
    let day = day_of(at);
    format!("{} {}", super::fmt::WEEKDAYS[weekday(day)], date_key(day))
}

/// The rows of a conversation at `width` columns of text.
fn rows(entries: &[Entry], agent: &str, tools: bool, width: usize) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let mut day = None;
    let mut last: Option<Speaker> = None;
    for e in entries {
        if e.speaker == Speaker::Tool && !tools {
            continue;
        }
        let mut row = |kind, text: String| {
            out.push(Row {
                kind,
                at: e.at,
                text,
            })
        };
        if day != Some(day_of(e.at)) {
            day = Some(day_of(e.at));
            last = None;
            row(RowKind::Day, day_text(e.at));
            row(RowKind::Blank, String::new());
        }
        // A reply and the calls it makes are one turn.
        let yours = e.speaker == Speaker::You;
        if yours || last.is_none_or(|l| l == Speaker::You) {
            let who = if yours { "You" } else { agent };
            let speaker = if yours { Speaker::You } else { Speaker::Agent };
            row(RowKind::Head(speaker), who.to_string());
        }
        last = Some(e.speaker);
        for line in e.text.lines() {
            for text in wrap(line, width) {
                row(RowKind::Text(e.speaker), text);
            }
        }
        row(RowKind::Blank, String::new());
    }
    // Calls in a row sit together.
    let mut i = 1;
    while i + 1 < out.len() {
        let tool = |r: &Row| r.kind == RowKind::Text(Speaker::Tool);
        if out[i].kind == RowKind::Blank && tool(&out[i - 1]) && tool(&out[i + 1]) {
            out.remove(i);
        } else {
            i += 1;
        }
    }
    out
}

impl Reader {
    pub(super) fn open(paths: Paths, id: String) -> Reader {
        let mut reader = Reader {
            paths,
            id,
            reply: None,
            loaded: None,
            rows: Vec::new(),
            cut_for: None,
            top: 0,
            page: 1,
            tools: true,
        };
        reader.start();
        reader
    }

    /// A window over a conversation that is already read.
    #[cfg(test)]
    pub(super) fn showing(id: &str, conversation: Conversation, area: Rect) -> Reader {
        let mut reader = Reader {
            paths: Paths::from_home(std::path::Path::new("/nowhere")),
            id: id.to_string(),
            reply: None,
            loaded: Some(Ok(conversation)),
            rows: Vec::new(),
            cut_for: None,
            top: 0,
            page: 1,
            tools: true,
        };
        reader.fit_to(area);
        reader
    }

    fn start(&mut self) {
        if self.reply.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (paths, id) = (self.paths.clone(), self.id.clone());
        std::thread::spawn(move || {
            let _ = tx.send(crate::conversation::read(&paths, &id));
        });
        self.reply = Some(rx);
    }

    /// Takes a finished read. True when the screen has something new.
    pub(super) fn poll(&mut self) -> bool {
        let Some(rx) = &self.reply else {
            return false;
        };
        self.loaded = Some(match rx.try_recv() {
            Ok(loaded) => loaded,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("The transcript could not be read.".into()),
        });
        self.reply = None;
        self.cut_for = None;
        true
    }

    /// Cuts the conversation for a screen of `area`, when that changed.
    pub(super) fn fit_to(&mut self, area: Rect) {
        // One row stays blank above the keys.
        let page = frame::window_rows(area, area.height).saturating_sub(1);
        self.page = usize::from(page).max(1);
        let width = usize::from(content_width(area)).saturating_sub(INDENT);
        let cut = (width, crate::tz::current());
        if let (true, Some(Ok(c))) = (self.cut_for != Some(cut), &self.loaded) {
            // The row at the top stays when the rows are cut again.
            let at = self.rows.get(self.top).map(|r| r.at);
            self.rows = rows(&c.entries, &c.agent, self.tools, width);
            self.top = at
                .and_then(|at| self.rows.iter().position(|r| r.at >= at))
                .unwrap_or(0);
            self.cut_for = Some(cut);
        }
        self.top = self.top.min(self.last_top());
    }

    fn last_top(&self) -> usize {
        self.rows.len().saturating_sub(self.page)
    }

    fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by).min(self.last_top());
    }

    fn is_prompt(&self, i: usize) -> bool {
        self.rows[i].kind == RowKind::Head(Speaker::You)
    }

    pub(super) fn key(&mut self, key: KeyEvent) -> Action {
        let page = self.page.saturating_sub(1).max(1) as isize;
        let half = (self.page / 2).max(1) as isize;
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') => return Action::Quit,
                KeyCode::Char('d') => self.scroll(half),
                KeyCode::Char('u') => self.scroll(-half),
                KeyCode::Char('f') => self.scroll(page),
                KeyCode::Char('b') => self.scroll(-page),
                _ => {}
            }
            return Action::None;
        }
        match key.code {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Esc | KeyCode::Enter | KeyCode::Backspace => return Action::Close,
            KeyCode::Down | KeyCode::Char('j') => self.scroll(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll(-1),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll(page),
            KeyCode::PageUp => self.scroll(-page),
            KeyCode::Home | KeyCode::Char('g') => self.top = 0,
            KeyCode::End | KeyCode::Char('G') => self.top = self.last_top(),
            KeyCode::Char('n') => {
                let next = (self.top + 1..self.rows.len()).find(|i| self.is_prompt(*i));
                self.top = next.unwrap_or(self.top).min(self.last_top());
            }
            KeyCode::Char('N') => {
                let before = (0..self.top.min(self.rows.len())).rfind(|i| self.is_prompt(*i));
                self.top = before.unwrap_or(0);
            }
            KeyCode::Char('t') => {
                self.tools = !self.tools;
                self.cut_for = None;
            }
            KeyCode::Char('r') => self.start(),
            _ => {}
        }
        Action::None
    }

    fn line(&self, row: &Row, pal: &Palette) -> Line<'static> {
        let ink = |i| Style::default().fg(pal.color(i));
        let bold = |s: Style| s.add_modifier(Modifier::BOLD);
        let pad = Span::raw(" ".repeat(INDENT));
        let text = row.text.clone();
        match row.kind {
            RowKind::Blank => Line::default(),
            RowKind::Day => Line::styled(text, bold(ink(pal.title))),
            RowKind::Head(speaker) => {
                let who = if speaker == Speaker::You {
                    pal.hi
                } else {
                    pal.live
                };
                let time = format!("{:<INDENT$}", &clock(row.at)[..5]);
                Line::from(vec![
                    Span::styled(time, ink(pal.inactive)),
                    Span::styled(text, bold(ink(who))),
                ])
            }
            RowKind::Text(Speaker::Tool) => {
                Line::from(vec![pad, Span::styled(text, ink(pal.inactive))])
            }
            RowKind::Text(_) => Line::from(vec![pad, Span::raw(text)]),
        }
    }

    /// Draws the window over the dashboard that is already on `screen`.
    pub(super) fn render(&self, screen: &mut Frame, pal: &Palette) {
        let area = screen.area();
        let shown = (self.top + self.page).min(self.rows.len());
        let mut title = format!("Session {}", short_id(&self.id));
        if !self.rows.is_empty() {
            let read = shown * 100 / self.rows.len();
            title.push_str(&format!(
                " \u{b7} {} \u{b7} {read}%",
                crate::tz::current().name()
            ));
        }
        let window = Window {
            title: &title,
            ink: pal.hi,
            width: content_width(area),
            height: area.height,
            keys: KEYS,
        };
        let content = frame::open(screen, area, pal, &window);
        let say = |text: &str| vec![Line::from(frame::dim(pal, text))];
        let lines = match &self.loaded {
            None => say("Reading the transcript..."),
            Some(Err(why)) => say(why),
            Some(Ok(_)) if self.rows.is_empty() => say("The transcript holds no messages."),
            Some(Ok(_)) => self.rows[self.top..shown]
                .iter()
                .map(|row| self.line(row, pal))
                .collect(),
        };
        screen.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), content);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_788_400_000;

    fn entry(after: i64, speaker: Speaker, text: &str) -> Entry {
        Entry {
            at: NOW + after,
            speaker,
            text: text.into(),
        }
    }

    fn reader(entries: Vec<Entry>, area: Rect) -> Reader {
        let agent = "Claude".to_string();
        Reader::showing("251a279c-5628", Conversation { agent, entries }, area)
    }

    fn talk() -> Vec<Entry> {
        vec![
            entry(0, Speaker::You, "fix the login"),
            entry(5, Speaker::Agent, "I will read the code first."),
            entry(6, Speaker::Tool, "Read  src/login.rs"),
            entry(7, Speaker::Tool, "Bash  run the tests"),
            entry(60, Speaker::Agent, "Done.\n\n    let a = 1;"),
            entry(90, Speaker::You, "thanks"),
        ]
    }

    fn press(r: &mut Reader, code: KeyCode) -> Action {
        r.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn draw(r: &Reader, width: u16, height: u16) -> String {
        use ratatui::{backend::TestBackend, Terminal};
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| r.render(f, &pal)).unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn a_line_wraps_between_words_and_a_long_word_is_cut() {
        assert_eq!(wrap("one two three", 8), ["one two", "three"]);
        assert_eq!(wrap("  a bb cc", 6), ["  a bb", "  cc"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4), [""]);
        for width in 1..12 {
            for row in wrap("ab \u{4f60}\u{597d}\u{4f60} a/very/long/path x", width) {
                assert!(width_of(&row) <= width.max(2), "{width}: {row:?}");
            }
        }
    }

    #[test]
    fn an_escape_sequence_never_reaches_the_terminal() {
        assert_eq!(wrap("\u{1b}[31mred\u{7}\tx", 40), ["[31mred    x"]);
    }

    #[test]
    fn a_reply_and_its_calls_are_one_turn_and_t_hides_the_calls() {
        let area = Rect::new(0, 0, 80, 24);
        let mut r = reader(talk(), area);

        let with = draw(&r, 80, 24);
        press(&mut r, KeyCode::Char('t'));
        r.fit_to(area);
        let without = draw(&r, 80, 24);

        assert_eq!(with.matches("Claude").count(), 1, "{with}");
        assert_eq!(with.matches("You").count(), 2, "{with}");
        assert!(
            with.contains("Bash  run the tests") && with.contains("100%"),
            "{with}"
        );
        assert!(
            !without.contains("Bash") && without.contains("Done."),
            "{without}"
        );
    }

    #[test]
    fn the_keys_scroll_and_jump_between_prompts() {
        let mut r = reader(talk(), Rect::new(0, 0, 80, 9));

        press(&mut r, KeyCode::Char('n'));
        let first = r.top;
        press(&mut r, KeyCode::End);
        let end = r.top;
        press(&mut r, KeyCode::PageDown);
        assert_eq!(r.top, end, "the end is the end");
        press(&mut r, KeyCode::Char('N'));

        assert_eq!((first, r.top), (2, 2));
        press(&mut r, KeyCode::Home);
        press(&mut r, KeyCode::Up);
        assert_eq!(r.top, 0);
        for (down, up) in [
            (KeyCode::Down, KeyCode::Up),
            (KeyCode::Char('j'), KeyCode::Char('k')),
        ] {
            press(&mut r, down);
            assert_eq!(r.top, 1);
            press(&mut r, up);
            assert_eq!(r.top, 0);
        }
        let mut ctrl = |c| {
            r.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
            r.top
        };
        assert_eq!((ctrl('d'), ctrl('u')), (1, 0));
        assert_eq!((ctrl('f'), ctrl('b')), (2, 0));
        assert_eq!(press(&mut r, KeyCode::Esc), Action::Close);
        assert_eq!(press(&mut r, KeyCode::Char('q')), Action::Quit);
    }

    #[test]
    fn the_window_leaves_the_dashboard_in_view_and_shows_every_key() {
        for (width, height) in [(80, 24), (140, 40), (220, 60)] {
            let r = reader(talk(), Rect::new(0, 0, width, height));
            let screen = draw(&r, width, height);
            let edge = screen.lines().nth(1).unwrap().trim_matches('"');
            assert!(edge.starts_with("  ") && edge.ends_with("  "), "{screen}");
            assert!(edge.contains("Session 251a279c"), "{screen}");
            assert!(screen.contains("esc back"), "{screen}");
        }
    }

    #[test]
    fn a_missing_transcript_says_why() {
        let mut r = Reader::open(
            Paths::from_home(std::path::Path::new("/nowhere")),
            "abc".into(),
        );
        while !r.poll() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        r.fit_to(Rect::new(0, 0, 120, 10));

        assert!(draw(&r, 120, 10).contains("no copy of it was kept"));
        press(&mut r, KeyCode::Char('n'));
        press(&mut r, KeyCode::Char('N'));
        assert_eq!(r.top, 0);
    }
}
