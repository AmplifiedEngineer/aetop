// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Conversation panel: the last messages of the selected session.

use super::app::App;
use super::frame;
use super::layout::PanelId;
use super::reader::Reader;
use super::theme::Palette;
use super::view;
use crate::run::Paths;
use aekit::tui::ratatui::layout::Rect;
use aekit::tui::ratatui::text::Line;
use aekit::tui::ratatui::widgets::Paragraph;
use aekit::tui::ratatui::Frame;
use ratatui_image::picker::Picker;

const TITLE: &str = "Conversation";

pub(super) struct Preview {
    reader: Reader,
    /// The time of the newest message the list showed when the read started.
    stamp: i64,
    /// Something is over the panel, so its images must not be drawn.
    covered: bool,
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Preview").field(&self.reader.id()).finish()
    }
}

impl Preview {
    pub(super) fn busy(&self) -> bool {
        self.reader.busy()
    }
}

/// The room inside the panel, `None` when the screen does not show it.
fn room(app: &App, pal: &Palette) -> Option<Rect> {
    if app.editor.is_some() {
        return None;
    }
    let (_, area) = view::placed(app.area, app)
        .panels
        .into_iter()
        .find(|(id, _)| *id == PanelId::Conversation)?;
    Some(frame::panel(pal, area, TITLE, Vec::new(), false).inner(area))
}

/// Cuts the conversation to the panel, which follows the size of the screen.
fn fit(app: &mut App, pal: &Palette) {
    let room = room(app, pal);
    if let (Some(p), Some(room)) = (&mut app.preview, room) {
        p.reader.cut(room.width, room.height);
    }
}

/// Puts a conversation that is already read on the panel.
#[cfg(test)]
pub(super) fn show(app: &mut App, mut reader: Reader) {
    reader.follow_the_end();
    app.preview = Some(Preview {
        reader,
        stamp: 0,
        covered: false,
    });
    let pal = app.theme.palette(app.depth);
    fit(app, &pal);
}

/// Follows the selected session, one read at a time. `overlay` says that a
/// window is over the dashboard. True when the screen has something new.
pub(super) fn poll(app: &mut App, paths: &Paths, picker: &Picker, overlay: bool) -> bool {
    let pal = app.theme.palette(app.depth);
    if room(app, &pal).is_none() {
        return false;
    }
    let covered = overlay
        || app.help.is_some()
        || app.details
        || app.budget_popup.is_some()
        || app.reset_popup;
    let mut changed = app.preview.as_mut().is_some_and(|p| p.reader.poll());
    let selected = app.selected_session();
    if selected.is_none() {
        changed |= app.preview.take().is_some();
    }
    if let Some(id) = selected {
        let stamp = app
            .data
            .iter()
            .flat_map(|d| &d.session_list)
            .find(|s| s.id == id)
            .map_or(0, |s| s.last);
        match &mut app.preview {
            Some(p) if p.reader.busy() => {}
            Some(p) if p.reader.id() == id => {
                if p.stamp != stamp {
                    p.stamp = stamp;
                    p.reader.start();
                }
            }
            _ => {
                app.preview = Some(Preview {
                    reader: Reader::tail(paths.clone(), id, picker.clone()),
                    stamp,
                    covered,
                });
                changed = true;
            }
        }
    }
    if let Some(p) = &mut app.preview {
        p.covered = covered;
    }
    fit(app, &pal);
    changed
}

pub(super) fn render(screen: &mut Frame, area: Rect, app: &App, pal: &Palette) {
    let block = frame::panel(pal, area, TITLE, Vec::new(), false);
    let inner = block.inner(area);
    screen.render_widget(block, area);
    match &app.preview {
        Some(p) => p.reader.draw(screen, inner, pal, !p.covered),
        None => {
            let line = Line::from(frame::dim(pal, "No session selected."));
            screen.render_widget(Paragraph::new(line), inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{Conversation, Entry, Speaker};
    use crate::tui::layout::Layout;

    const NOW: i64 = 1_788_400_000;

    fn app_on_sessions(width: u16) -> App {
        let mut app = App::new(crate::query::Range::All);
        app.area = Rect::new(0, 0, width, 40);
        app.layout = Layout::parse("A=session.list,session.details,session.conversation|").unwrap();
        app
    }

    fn conversation_room(width: u16) -> Option<Rect> {
        let app = app_on_sessions(width);
        room(&app, &app.theme.palette(app.depth))
    }

    #[test]
    fn a_narrow_screen_leaves_the_panel_out_and_the_others_keep_their_row() {
        let narrow = view::placed(Rect::new(0, 0, 100, 40), &app_on_sessions(100)).panels;

        assert_eq!(conversation_room(100), None);
        assert_eq!(
            narrow.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [PanelId::SessionList, PanelId::Session]
        );
        assert_eq!(narrow[0].1.y, narrow[1].1.y);
        assert!(conversation_room(150).is_some());
    }

    #[test]
    fn the_panel_shows_the_last_messages_and_no_tool_calls() {
        // Arrange
        let mut app = app_on_sessions(150);
        app.data = Some(crate::tui::data::Data::build(
            &crate::tui::sample::events(NOW),
            Default::default(),
            NOW,
            app.range,
            "",
        ));
        let said = |after: i64, speaker, text: String| Entry {
            at: NOW + after,
            speaker,
            text,
            image: None,
        };
        let mut entries: Vec<Entry> = (0..40)
            .map(|i| said(i, Speaker::You, format!("question {i}")))
            .collect();
        entries.push(said(50, Speaker::Tool, "Bash: a call".into()));
        let agent = "Claude".to_string();
        let reader = Reader::showing("one", Conversation { agent, entries }, app.area);

        // Act
        show(&mut app, reader);
        let mut terminal = aekit::tui::ratatui::Terminal::new(
            aekit::tui::ratatui::backend::TestBackend::new(150, 40),
        )
        .unwrap();
        terminal.draw(|f| view::render(f, &app)).unwrap();
        let screen = format!("{}", terminal.backend());

        // Assert
        assert!(screen.contains("question 39"), "{screen}");
        assert!(!screen.contains("question 0 "), "{screen}");
        assert!(!screen.contains("a call"), "{screen}");
    }
}
