// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The reader: the whole conversation of one session in a large window over
//! the dashboard. It reads the transcript on a thread of its own and changes nothing.

use super::frame::{self, Window};
use super::markdown::{self, Kind, Piece};
use super::pictures::Pictures;
use super::theme::{Palette, PaletteExt};
use crate::aggregate::date_key;
use crate::conversation::{Conversation, Entry, Speaker};
use crate::query::{clock, day_of, short_id, weekday};
use crate::run::Paths;
use aekit::tui::ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use aekit::tui::ratatui::layout::{Rect, Size};
use aekit::tui::ratatui::style::{Modifier, Style};
use aekit::tui::ratatui::text::{Line, Span};
use aekit::tui::ratatui::widgets::{Paragraph, Wrap};
use aekit::tui::ratatui::Frame;
use ratatui_image::picker::Picker;
use ratatui_image::sliced::SlicedImage;
use std::sync::mpsc::{Receiver, TryRecvError};

/// The column the text starts at, after the time.
const INDENT: usize = 7;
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
    /// One row of the image of entry `entry`, `line` rows below its top.
    Image {
        entry: usize,
        line: u16,
        size: Size,
    },
    Blank,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    kind: RowKind,
    at: i64,
    pieces: Vec<Piece>,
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
    pictures: Pictures,
    /// Whether the view stays on the last row.
    follow: bool,
}

/// The columns a window holds on a screen of `area`.
fn content_width(area: Rect) -> u16 {
    area.width.saturating_sub(frame::WINDOW_COLUMNS + 2 * SIDE)
}

/// How a piece of a message is drawn. The text keeps the colour of the window.
fn style(kind: Kind, pal: &Palette) -> Style {
    let plain = Style::default();
    let ink = |i| plain.fg(pal.color(i));
    let bold = Modifier::BOLD;
    match kind {
        Kind::Text => plain,
        Kind::Strong => plain.add_modifier(bold),
        Kind::Emphasis => plain.add_modifier(Modifier::ITALIC),
        Kind::Struck => plain.add_modifier(Modifier::CROSSED_OUT),
        Kind::Heading => ink(pal.title).add_modifier(bold | Modifier::UNDERLINED),
        Kind::Code => ink(pal.hi),
        Kind::Keyword => ink(pal.hi).add_modifier(bold),
        Kind::Str | Kind::Added => ink(pal.live),
        Kind::Number => ink(pal.warn),
        Kind::Removed => ink(pal.error),
        Kind::Quiet | Kind::Comment => ink(pal.inactive),
    }
}

fn day_text(at: i64) -> String {
    let day = day_of(at);
    format!("{} {}", super::fmt::WEEKDAYS[weekday(day)], date_key(day))
}

/// The rows of a conversation at `width` columns of text.
fn rows(
    entries: &[Entry],
    agent: &str,
    tools: bool,
    width: usize,
    pictures: &Pictures,
) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let mut day = None;
    let mut last: Option<Speaker> = None;
    for (entry, e) in entries.iter().enumerate() {
        if e.speaker == Speaker::Tool && !tools {
            continue;
        }
        let mut row = |kind, pieces: Vec<Piece>| {
            out.push(Row {
                kind,
                at: e.at,
                pieces,
            })
        };
        let plain = |text: &str| vec![(Kind::Text, text.to_string())];
        if day != Some(day_of(e.at)) {
            day = Some(day_of(e.at));
            last = None;
            row(RowKind::Day, plain(&day_text(e.at)));
            row(RowKind::Blank, Vec::new());
        }
        // A reply and the calls it makes are one turn.
        let yours = e.speaker == Speaker::You;
        // An image of a prompt stays under the head of its text.
        let attached = yours && e.image.is_some() && last == Some(Speaker::You);
        if (yours && !attached) || last.is_none_or(|l| l == Speaker::You && !yours) {
            let who = if yours { "You" } else { agent };
            let speaker = if yours { Speaker::You } else { Speaker::Agent };
            row(RowKind::Head(speaker), plain(who));
        }
        last = Some(e.speaker);
        let columns = u16::try_from(width).unwrap_or(u16::MAX);
        let size = e
            .image
            .as_ref()
            .and_then(|data| pictures.size(data, columns));
        if let Some(size) = size {
            for line in 0..size.height {
                row(RowKind::Image { entry, line, size }, Vec::new());
            }
            row(RowKind::Blank, Vec::new());
            continue;
        }
        let lines = if e.speaker == Speaker::Tool {
            e.text
                .lines()
                .flat_map(|line| markdown::wrap(&plain(line), &[], &[], width))
                .collect()
        } else {
            markdown::rows(&e.text, width)
        };
        for pieces in lines {
            row(RowKind::Text(e.speaker), pieces);
        }
        row(RowKind::Blank, Vec::new());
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
    pub(super) fn open(paths: Paths, id: String, picker: Picker) -> Reader {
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
            pictures: Pictures::new(picker),
            follow: false,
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
            pictures: Pictures::new(Picker::halfblocks()),
            follow: false,
        };
        reader.fit_to(area);
        reader
    }

    /// A view of the last messages only, with no tool calls, for a panel.
    pub(super) fn tail(paths: Paths, id: String, picker: Picker) -> Reader {
        let mut reader = Reader::open(paths, id, picker);
        reader.tools = false;
        reader.follow = true;
        reader
    }

    /// Makes a view that is already read behave as `tail` does.
    #[cfg(test)]
    pub(super) fn follow_the_end(&mut self) {
        self.tools = false;
        self.follow = true;
        self.cut_for = None;
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    /// Whether a read is on its way.
    pub(super) fn busy(&self) -> bool {
        self.reply.is_some()
    }

    /// Reads the transcript again.
    pub(super) fn start(&mut self) {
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
        self.cut(content_width(area), page);
    }

    /// Cuts the conversation for `page` rows of `columns` columns.
    pub(super) fn cut(&mut self, columns: u16, page: u16) {
        self.page = usize::from(page).max(1);
        let width = usize::from(columns).saturating_sub(INDENT);
        let cut = (width, crate::tz::current());
        if let (true, Some(Ok(c))) = (self.cut_for != Some(cut), &self.loaded) {
            // The row at the top stays when the rows are cut again.
            let at = self.rows.get(self.top).map(|r| r.at);
            self.pictures.clear();
            self.rows = rows(&c.entries, &c.agent, self.tools, width, &self.pictures);
            self.top = at
                .and_then(|at| self.rows.iter().position(|r| r.at >= at))
                .unwrap_or(0);
            self.cut_for = Some(cut);
        }
        self.top = match self.follow {
            true => self.last_top(),
            false => self.top.min(self.last_top()),
        };
        self.prepare_pictures();
    }

    /// Readies the images that are on the screen now.
    fn prepare_pictures(&mut self) {
        let Some(Ok(c)) = &self.loaded else { return };
        for row in self.rows.iter().skip(self.top).take(self.page) {
            if let RowKind::Image { entry, size, .. } = row.kind {
                if let Some(data) = c.entries.get(entry).and_then(|e| e.image.as_ref()) {
                    self.pictures.prepare(entry, data, size);
                }
            }
        }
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
        let text: String = row.pieces.iter().map(|(_, t)| t.as_str()).collect();
        match row.kind {
            RowKind::Blank | RowKind::Image { .. } => Line::default(),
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
            RowKind::Text(_) => {
                let spans = row
                    .pieces
                    .iter()
                    .map(|(kind, t)| Span::styled(t.clone(), style(*kind, pal)));
                Line::from(std::iter::once(pad).chain(spans).collect::<Vec<_>>())
            }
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
        self.draw(screen, content, pal, true);
    }

    /// Draws the rows in view into `content`, with their images when `pictures`.
    pub(super) fn draw(&self, screen: &mut Frame, content: Rect, pal: &Palette, pictures: bool) {
        let shown = (self.top + self.page).min(self.rows.len());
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
        if pictures {
            self.render_pictures(screen, content, shown);
        }
    }

    /// Draws each image with a row on the screen, cut where it leaves it.
    fn render_pictures(&self, screen: &mut Frame, content: Rect, shown: usize) {
        let page = u16::try_from(shown.saturating_sub(self.top)).unwrap_or(u16::MAX);
        let area = Rect {
            height: content.height.min(page),
            ..content
        };
        let mut drawn = None;
        for (at, row) in self.rows.iter().enumerate().take(shown).skip(self.top) {
            let RowKind::Image { entry, line, .. } = row.kind else {
                continue;
            };
            if drawn == Some(entry) {
                continue;
            }
            drawn = Some(entry);
            let Some(picture) = self.pictures.get(entry) else {
                continue;
            };
            // Negative when the top of the image is above the window.
            let above = i16::try_from(at - self.top).unwrap_or(i16::MAX);
            let y = above.saturating_sub_unsigned(line);
            let x = i16::try_from(INDENT).unwrap_or(0);
            screen.render_widget(SlicedImage::new(picture, (x, y).into()), area);
        }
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
            image: None,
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
        use aekit::tui::ratatui::{backend::TestBackend, Terminal};
        let pal = crate::tui::theme::Theme::Mono.palette(Default::default());
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| r.render(f, &pal)).unwrap();
        terminal.backend().to_string()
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
            let margin = usize::from(SIDE);
            let left = edge.chars().take_while(|c| *c == ' ').count();
            let right = edge.chars().rev().take_while(|c| *c == ' ').count();
            assert_eq!((left, right), (margin, margin), "{screen}");
            assert!(edge.contains("Session 251a279c"), "{screen}");
            assert!(screen.contains("esc back"), "{screen}");
        }
    }

    /// A 40 by 80 pixel PNG with stripes of half a row.
    fn png() -> String {
        use base64::Engine;
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(40, 80, |_, y| {
            image::Rgb([200 * u8::from(y / 10 % 2 == 0), 40, 40])
        })
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
    }

    #[test]
    fn an_image_takes_rows_and_is_cut_as_it_scrolls_out_of_view() {
        let mut entries = vec![
            entry(0, Speaker::You, "look"),
            entry(0, Speaker::You, "[image]"),
        ];
        entries[1].image = Some(png());
        entries.extend((1..9).map(|i| entry(i, Speaker::Agent, "after")));
        let area = Rect::new(0, 0, 80, 12);
        let mut r = reader(entries, area);

        let top = draw(&r, 80, 12);
        press(&mut r, KeyCode::End);
        r.fit_to(area);
        let end = draw(&r, 80, 12);

        assert!(
            top.contains('\u{2580}') || top.contains('\u{2584}'),
            "{top}"
        );
        assert!(!top.contains("[image]"), "{top}");
        assert_eq!(top.matches("You").count(), 1, "{top}");
        assert!(end.contains("after"), "{end}");
        for row in 0..r.rows.len() {
            r.top = row.min(r.last_top());
            r.fit_to(area);
            draw(&r, 80, 12);
        }
    }

    #[test]
    fn a_missing_transcript_says_why() {
        let mut r = Reader::open(
            Paths::from_home(std::path::Path::new("/nowhere")),
            "abc".into(),
            Picker::halfblocks(),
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
