// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The interactive AE Agent Budget Dashboard (`aetop`). `data` is the snapshot it
//! draws, `worker` keeps it fresh in the background, `app` is the state and
//! keys, `view` draws a frame, and `run` is the terminal loop around them.

#[cfg(test)]
use aekit::a11y;
pub mod account;
pub mod app;
pub mod arrange;
pub mod budget;
pub mod budget_popup;
pub mod burnup;
pub mod chart;
pub mod data;
pub mod editor;
pub mod editor_view;
pub mod fmt;
pub mod icon;
pub mod keys;
pub mod layout;
pub mod machine;
pub mod notice;
mod overview_panels;
mod overview_reader;
pub mod panels;
#[cfg(test)]
mod parity;
mod preview;
pub mod projection;
mod reader;
pub mod reset_popup;
#[cfg(test)]
mod sample;
#[cfg(test)]
mod screenshot;
mod session_charts;
pub mod session_details;
mod session_insights;
pub mod session_reader;
pub mod sessions_view;
#[cfg(test)]
mod snapshots;
pub mod sort;
mod summary;
/// The shared themes, with the traits that turn their inks into colors.
pub mod theme {
    pub use aekit::theme::*;
    pub use aekit::tui::{PaletteExt, RgbExt};
}
mod stop;
pub mod ui_state;
pub mod view;
pub mod worker;

use super::query::Range;
use super::run::Paths;
use aekit::tui::ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind,
};
use aekit::tui::ratatui::crossterm::execute;
use aekit::tui::terminal::{run_until, Ended};
use app::{App, Effect};
use serde_json::Value;
use sessions_view::SessionsView;
use std::path::Path;
use std::time::{Duration, Instant};
use theme::{ColorDepth, Theme};
use ui_state::{Autosave, Flushed};
use worker::{Update, Worker};

/// The config key that holds whether the account email is masked.
const MASK_ACCOUNT_KEY: &str = "usage.maskAccount";

/// How long the loop waits for a key before it checks for new data.
const TICK: Duration = Duration::from_millis(200);
/// The wait while the selected session is being read, so it shows at once.
const READING_TICK: Duration = Duration::from_millis(15);
/// How long the view may take to end after a signal. Reading a terminal that
/// has closed never returns, and the process must not stay behind.
const STOP_GRACE: Duration = Duration::from_secs(1);

/// The theme to start with: `NO_COLOR` forces `mono`, else the `usage.theme`
/// config key, which is `default` unless set.
fn start_theme(no_color: bool) -> Theme {
    if no_color {
        return Theme::Mono;
    }
    crate::config::resolve(&crate::util::paths::home_dir(), "usage.theme")
        .and_then(|value| value.as_str().and_then(Theme::parse))
        .unwrap_or_default()
}

/// Whether the header masks an unnamed email account: the choice aetop stored, else
/// the `usage.maskAccount` config key, which is on unless set.
pub(crate) fn start_mask_account(home: &Path) -> bool {
    crate::config::resolve(home, MASK_ACCOUNT_KEY)
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

/// Stores the mask choice. A failed write is the one thing worth a note.
fn save_mask_account(home: &Path, mask: bool) -> Option<String> {
    crate::config::save_app(home, MASK_ACCOUNT_KEY, &Value::from(mask))
        .err()
        .map(|e| format!("Account mask not saved: {e}"))
}

/// The range to open on: the `--range` flag, else the stored one, else the
/// current month.
fn start_range(
    flag: Option<Range>,
    saved: &ui_state::UiState,
    week: crate::query::WeekStart,
) -> Range {
    flag.or_else(|| {
        saved
            .range
            .as_deref()
            .and_then(|r| Range::parse_with(Some(r), week))
    })
    .unwrap_or(Range::CurrentMonth)
}

/// The state to store. A range that only came from `--range` is not stored
/// until the user changes it, so a one-off flag does not stick.
fn state_to_save(app: &App, flag: Option<Range>, saved: &ui_state::UiState) -> ui_state::UiState {
    let mut state = app.ui_state();
    if flag == Some(app.range) {
        state.range = saved.range.clone();
    }
    state
}

/// What the loop keeps beside the app, so a finished reset can bring it back
/// in step with the cleared store.
struct Reset<'a> {
    app: &'a mut App,
    autosave: &'a mut Autosave,
    flag: &'a mut Option<Range>,
    saved: &'a mut ui_state::UiState,
    last_saved: &'a mut ui_state::UiState,
}

impl Reset<'_> {
    /// Applies the result of clearing the store. On success the pending layout
    /// text is dropped and the defaults are not written back, and a `--range`
    /// flag cannot bring the old range back. On a failure nothing here changes
    /// except the footer note.
    fn finish(self, cleared: Result<(), String>) -> Effect {
        let ok = cleared.is_ok();
        let effect = self.app.reset_done(cleared);
        if ok {
            self.autosave.discard();
            *self.flag = None;
            *self.saved = ui_state::UiState::default();
            *self.last_saved = state_to_save(self.app, *self.flag, self.saved);
        }
        effect
    }
}

/// Runs the view until the user quits. Restores the terminal on every exit,
/// including a panic (ratatui installs the hook). After SIGTERM or SIGHUP it
/// ends the process with that signal instead of returning.
/// Opens the view on `range` and, when given, on the account `account_key`.
pub fn run(paths: &Paths, range: Option<Range>, account_key: Option<String>) -> Result<(), String> {
    crate::price_refresh::spawn(&crate::util::paths::home_dir(), &paths.price_cache);
    // Nothing may write to stderr while the screen is drawn.
    crate::say::hold();
    let pulse = crate::heartbeat::start_dashboard_pulse(paths);
    let (stop, requests) = stop::Stop::watch().map_err(|e| format!("signal error: {e}"))?;
    let mut terminal = aekit::tui::ratatui::init();
    release_mouse_on_panic();
    let picker = aekit::tui::images::Picker::query();
    let (paths, seen) = (paths.clone(), stop.clone());
    let ui = move || event_loop(&mut terminal, &paths, range, account_key, &picker, &seen);
    let ended = run_until(ui, &requests, STOP_GRACE);
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    let restored = aekit::tui::ratatui::try_restore();
    drop(pulse);
    // A terminal that is gone takes no notices, and printing to it would panic.
    if restored.is_ok() {
        crate::say::release();
    }
    stop.end_process();
    let result = match ended {
        Ended::Finished(result) => result,
        Ended::Unresponsive => Err(std::io::Error::other("the terminal stopped responding")),
    };
    result.map_err(|e| format!("terminal error: {e}"))
}

/// Gives the mouse back to the terminal before the panic hook of ratatui, which
/// restores everything else.
fn release_mouse_on_panic() {
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
        restore(info);
    }));
}

/// Reads the mouse only while the layout editor is open, so text can be
/// selected with it on every other screen.
fn capture_mouse(on: bool) -> std::io::Result<()> {
    if on {
        execute!(std::io::stdout(), EnableMouseCapture)
    } else {
        execute!(std::io::stdout(), DisableMouseCapture)
    }
}

fn event_loop(
    terminal: &mut aekit::tui::ratatui::DefaultTerminal,
    paths: &Paths,
    range: Option<Range>,
    account_key: Option<String>,
    picker: &aekit::tui::images::Picker,
    stop: &stop::Stop,
) -> std::io::Result<()> {
    let home = crate::util::paths::home_dir();
    let mut saved = ui_state::load(&home);
    let week = super::entry::configured_week_start();
    let mut flag = range;
    let range = start_range(flag, &saved, week);
    let mut app = App::new(range);
    let (layout, layout_warning) = ui_state::load_layout(&home);
    app.layout = layout;
    app.apply_ui_state(&saved);
    if let Some(key) = account_key {
        app.account = account::AccountSel::Key(key);
    }
    app.note = layout_warning;
    let mut last_saved = state_to_save(&app, flag, &saved);
    let mut autosave = Autosave::default();
    app.sources = paths.claude_projects.display().to_string();
    app.week_start = super::entry::configured_week_start();
    // NO_COLOR counts when it is set to anything but empty.
    app.no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    app.theme = start_theme(app.no_color);
    app.mask_account = start_mask_account(&home);
    let env = |k: &str| std::env::var(k).ok();
    app.icon = icon::Icon::detect(
        app.no_color,
        env("TERM").as_deref(),
        [
            env("LC_ALL").as_deref(),
            env("LC_CTYPE").as_deref(),
            env("LANG").as_deref(),
        ],
        env("AETOP_ICON_WIDTH").as_deref(),
    );
    app.dots_off = env("AETOP_DOTS").is_some_and(|v| v.trim() == "0");
    app.depth = ColorDepth::detect(
        std::env::var("COLORTERM").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
    );
    app.telemetry = Some(super::telemetry_status::detect_here(paths));
    let worker = Worker::spawn(
        paths.clone(),
        app.range,
        app.filter.clone(),
        app.account.clone(),
        app.machine.clone(),
        app.refresh_every,
    );
    let mut sessions = SessionsLoop::new(paths.clone());
    let mut reader: Option<reader::Reader> = None;
    let mut details = session_reader::Reader::new(paths.clone());
    let mut overview = overview_reader::Reader::new(paths.clone());
    // A frame costs far more than the check for one, so an idle screen is left alone.
    let mut dirty = true;
    let mut drawn_at = 0;
    let mut mouse = false;
    while !app.quit && !stop.requested() {
        if mouse != app.editor.is_some() {
            mouse = !mouse;
            capture_mouse(mouse)?;
        }
        let area = terminal.size().map(Into::into)?;
        dirty |= area != app.area;
        app.area = area;
        sessions.poll();
        dirty |= details.poll(&mut app);
        dirty |= overview.poll(&mut app);
        dirty |= preview::poll(&mut app, paths, picker, reader.is_some());
        if let Some(reader) = &mut reader {
            dirty |= reader.poll();
            reader.fit_to(area);
        }
        let now = crate::util::time::now_secs();
        if needs_frame(dirty, sessions.view.is_some(), drawn_at, now) {
            terminal.draw(|frame| {
                let pal = app.theme.palette(app.depth);
                match &sessions.view {
                    Some(v) => sessions_view::render(frame, v, &pal, now, app.icon),
                    None => view::render(frame, &app),
                }
                if let Some(reader) = &reader {
                    reader.render(frame, &pal);
                }
            })?;
            dirty = false;
            drawn_at = now;
        }
        if event::poll({
            let reading = app.preview.as_ref().is_some_and(preview::Preview::busy);
            if details.busy() || overview.busy() || reading {
                READING_TICK
            } else {
                TICK
            }
        })? {
            dirty = true;
            // A resize needs no handling: the next draw reads the new size.
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press && reader.is_some() => {
                    match reader.as_mut().map(|r| r.key(key)) {
                        Some(reader::Action::Close) => reader = None,
                        Some(reader::Action::Quit) => app.quit = true,
                        _ => {}
                    }
                    if let Some(reader) = &mut reader {
                        reader.fit_to(area);
                    }
                }
                Event::Key(key) if key.kind == KeyEventKind::Press && sessions.view.is_some() => {
                    if sessions.key(key) == sessions_view::Action::Quit {
                        app.quit = true;
                    }
                }
                Event::Key(key) if key.kind == KeyEventKind::Press => match app.key(key) {
                    Effect::Requery => {
                        worker.ask(app.range, &app.filter, &app.account, &app.machine)
                    }
                    Effect::Sessions => sessions.open(),
                    Effect::Read(id) => {
                        reader = Some(reader::Reader::open(paths.clone(), id, picker.clone()));
                    }
                    Effect::SaveLayout(text) => autosave.push(text),
                    Effect::SaveBudget(usd) => {
                        app.note = Some(save_budget(&home, usd));
                        worker.ask(app.range, &app.filter, &app.account, &app.machine);
                    }
                    Effect::SaveMaskAccount(mask) => {
                        if let Some(why) = save_mask_account(&home, mask) {
                            app.note = Some(why);
                        }
                    }
                    Effect::ResetUsage => worker.reset(),
                    Effect::ResetPrefs => {
                        let cleared = ui_state::reset(&home);
                        let reset = Reset {
                            app: &mut app,
                            autosave: &mut autosave,
                            flag: &mut flag,
                            saved: &mut saved,
                            last_saved: &mut last_saved,
                        };
                        if let Effect::Requery = reset.finish(cleared) {
                            worker.ask(app.range, &app.filter, &app.account, &app.machine);
                        }
                    }
                    Effect::None => {}
                },
                Event::Mouse(event) if sessions.view.is_none() => {
                    if let Effect::SaveLayout(text) = app.mouse(event) {
                        autosave.push(text);
                    }
                }
                _ => {}
            }
        }
        // Pending layout changes go out every 200 ms while the editor is open,
        // and at once when it closes or the program quits.
        let force = app.editor.is_none() || app.quit;
        match autosave.flush(Instant::now(), force, |text| {
            ui_state::save_layout(&home, text)
        }) {
            Flushed::Idle | Flushed::Saved => {}
            Flushed::Failed(text) => {
                app.note = Some(text);
                dirty = true;
            }
        }
        let now_state = state_to_save(&app, flag, &saved);
        if now_state != last_saved {
            ui_state::save(&home, &now_state);
            last_saved = now_state;
        }
        while let Some(update) = worker.updates.try_recv() {
            dirty = true;
            match update {
                Update::Data(data) => {
                    // A reply for an earlier range or time zone may still be in flight.
                    if data.range == app.range
                        && data.filter == app.filter
                        && data.zone == crate::tz::current()
                    {
                        app.refresh(*data);
                        app.telemetry = Some(super::telemetry_status::detect_here(paths));
                    }
                }
                Update::Error(e) => app.error = Some(e),
                Update::Indexing(progress) => app.indexing = progress,
            }
        }
    }
    if let Some(why) = autosave.finish(|text| ui_state::save_layout(&home, text)) {
        crate::say::notice(&why);
    }
    Ok(())
}

/// Whether to draw. The main view shows only what its snapshot holds, so it
/// changes with an event or an update. The Sessions list shows ages, so it is
/// drawn once a second too.
fn needs_frame(dirty: bool, sessions_open: bool, drawn_at: i64, now: i64) -> bool {
    dirty || (sessions_open && drawn_at != now)
}

/// Stores the manual monthly budget and says what happened.
fn save_budget(home: &std::path::Path, usd: f64) -> String {
    save_budget_with(usd, |value| {
        crate::config::save_app(home, budget_popup::KEY, value)
    })
}

/// [`save_budget`] with the write given, so the words can be tested.
fn save_budget_with(
    usd: f64,
    write: impl FnOnce(&serde_json::Value) -> Result<(), String>,
) -> String {
    match write(&serde_json::Value::from(usd)) {
        Ok(()) if usd > 0.0 => format!("Manual monthly budget set to {}", fmt::money(usd)),
        Ok(()) => "Manual monthly budget cleared".to_string(),
        Err(why) => format!("Budget not saved: {why}"),
    }
}

type Loaded = Result<(Vec<crate::session_view::Record>, i64), String>;

/// How long a Sessions read waits on a writer before it gives up.
const SESSIONS_READ_WAIT: Duration = Duration::from_millis(300);

/// Reads without schema work: the Sessions panel refreshes often and must not
/// migrate or create the store.
fn read_sessions(db: &std::path::Path) -> Loaded {
    let conn = crate::db::open_read_only(db, SESSIONS_READ_WAIT)?;
    let records = crate::sessions::recent_or_usage(&conn, crate::sessions::RECENT_LIMIT)?;
    Ok((records, crate::util::time::now_secs()))
}

/// The Sessions view and the thread that reads it. A read opens the store, so
/// it runs off the draw loop and the screen never waits on it. At most one
/// read is in flight.
struct SessionsLoop {
    paths: crate::run::Paths,
    view: Option<SessionsView>,
    reply: Option<std::sync::mpsc::Receiver<Loaded>>,
    last_read: Option<std::time::Instant>,
}

impl SessionsLoop {
    fn new(paths: crate::run::Paths) -> Self {
        SessionsLoop {
            paths,
            view: None,
            reply: None,
            last_read: None,
        }
    }

    fn open(&mut self) {
        self.view = Some(SessionsView::default());
        self.start();
    }

    fn start(&mut self) {
        if self.reply.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let db = self.paths.db.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read_sessions(&db));
        });
        self.reply = Some(rx);
        self.last_read = Some(std::time::Instant::now());
    }

    fn key(
        &mut self,
        key: aekit::tui::ratatui::crossterm::event::KeyEvent,
    ) -> sessions_view::Action {
        let action = match self.view.as_mut() {
            Some(v) => v.key(key),
            None => sessions_view::Action::None,
        };
        match action {
            sessions_view::Action::Close => self.view = None,
            sessions_view::Action::Refresh => self.start(),
            _ => {}
        }
        action
    }

    /// Takes a finished read and starts the next one when the view is open and
    /// the last one is old.
    fn poll(&mut self) {
        let Some(view) = self.view.as_mut() else {
            self.reply = None;
            return;
        };
        if let Some(rx) = &self.reply {
            if let Ok(result) = rx.try_recv() {
                match result {
                    Ok((records, now)) => view.refresh(records, now),
                    Err(e) => view.fail(e),
                }
                self.reply = None;
            }
        }
        let due = self
            .last_read
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(sessions_view::REFRESH_SECONDS));
        if due {
            self.start();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::WeekStart;

    #[test]
    fn an_idle_main_view_is_not_drawn_again_and_the_sessions_list_is_once_a_second() {
        // (dirty, sessions open, drawn at, now, draws)
        for (dirty, open, drawn_at, now, draws) in [
            (true, false, 5, 5, true),
            (false, false, 5, 90, false),
            (false, true, 5, 5, false),
            (false, true, 5, 6, true),
        ] {
            assert_eq!(needs_frame(dirty, open, drawn_at, now), draws);
        }
    }

    fn saved(range: Option<&str>) -> ui_state::UiState {
        ui_state::UiState {
            range: range.map(str::to_string),
            ..Default::default()
        }
    }

    fn store(tag: &str) -> std::path::PathBuf {
        crate::util::scratch_dir(tag)
    }

    #[test]
    fn the_mask_is_on_when_nothing_is_set() {
        let home = store("mask-default");

        assert!(start_mask_account(&home));
    }

    #[test]
    fn the_config_key_turns_the_mask_off() {
        let home = store("mask-config");
        crate::config::put_unchecked(&home, MASK_ACCOUNT_KEY, Value::from(false));

        assert!(!start_mask_account(&home));
    }

    #[test]
    fn a_toggle_is_stored_and_wins_over_the_config_key_on_the_next_start() {
        let home = store("mask-toggle");
        crate::config::put_unchecked(&home, MASK_ACCOUNT_KEY, Value::from(true));
        let mut app = App::new(Range::All);
        app.mask_account = start_mask_account(&home);

        let Effect::SaveMaskAccount(mask) =
            app.key(aekit::tui::ratatui::crossterm::event::KeyEvent::from(
                aekit::tui::ratatui::crossterm::event::KeyCode::Char('o'),
            ))
        else {
            panic!("the mask key must ask to store the choice");
        };
        let note = save_mask_account(&home, mask);

        assert_eq!(note, None);
        assert!(!app.mask_account);
        assert!(!start_mask_account(&home));
    }

    #[test]
    fn without_a_config_file_the_toggle_creates_it_and_says_nothing() {
        let home = crate::util::scratch_dir("mask-no-store");

        let note = save_mask_account(&home, true);

        assert_eq!(note, None);
        assert!(crate::config::root(&home).join("config.json").is_file());
        assert!(start_mask_account(&home));
    }

    #[test]
    fn a_failed_write_says_the_mask_was_not_saved() {
        let home = crate::util::scratch_dir("mask-failed-write");
        let root = crate::config::root(&home);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.json"), b"not json at all").unwrap();

        let note = save_mask_account(&home, true);

        assert!(
            note.is_some_and(|n| n.starts_with("Account mask not saved:")),
            "a file that cannot be read must say so"
        );
    }

    #[test]
    fn the_budget_note_says_set_cleared_or_not_saved() {
        let set = save_budget_with(1000.0, |_| Ok(()));
        let cleared = save_budget_with(0.0, |_| Ok(()));
        let failed = save_budget_with(5.0, |_| Err("no config store yet".to_string()));

        assert_eq!(set, "Manual monthly budget set to $1,000.00");
        assert_eq!(cleared, "Manual monthly budget cleared");
        assert_eq!(failed, "Budget not saved: no config store yet");
    }

    #[test]
    fn the_range_flag_beats_the_stored_range() {
        let got = start_range(Some(Range::Today), &saved(Some("30d")), WeekStart::Monday);

        assert_eq!(got, Range::Today);
    }

    #[test]
    fn the_stored_range_is_used_when_there_is_no_flag() {
        let got = start_range(None, &saved(Some("30d")), WeekStart::Monday);

        assert_eq!(got, Range::LastDays(30));
    }

    #[test]
    fn a_missing_or_invalid_stored_range_opens_on_the_current_month() {
        let month = Range::CurrentMonth;

        assert_eq!(start_range(None, &saved(None), WeekStart::Monday), month);
        assert_eq!(
            start_range(None, &saved(Some("nonsense")), WeekStart::Monday),
            month
        );
    }

    #[test]
    fn a_flag_range_is_not_stored_until_the_user_changes_it() {
        let mut app = App::new(Range::Today);
        let stored = saved(Some("30d"));

        let untouched = state_to_save(&app, Some(Range::Today), &stored);
        app.range = Range::All;
        let changed = state_to_save(&app, Some(Range::Today), &stored);

        assert_eq!(untouched.range.as_deref(), Some("30d"));
        assert_eq!(changed.range.as_deref(), Some("all"));
    }

    fn finish_reset(
        app: &mut App,
        flag: Option<Range>,
        cleared: Result<(), String>,
    ) -> (
        Effect,
        Autosave,
        Option<Range>,
        ui_state::UiState,
        ui_state::UiState,
    ) {
        let mut autosave = Autosave::default();
        autosave.push("Old=spend".into());
        let mut flag = flag;
        let mut stored = saved(Some("30d"));
        let mut last_saved = saved(Some("30d"));
        let effect = Reset {
            app,
            autosave: &mut autosave,
            flag: &mut flag,
            saved: &mut stored,
            last_saved: &mut last_saved,
        }
        .finish(cleared);
        (effect, autosave, flag, stored, last_saved)
    }

    #[test]
    fn a_cleared_store_drops_the_pending_layout_the_flag_and_the_stored_state() {
        // Arrange
        let mut app = App::new(Range::Today);

        // Act
        let (_, mut autosave, flag, stored, last_saved) =
            finish_reset(&mut app, Some(Range::Today), Ok(()));

        // Assert
        let flushed = autosave.flush(Instant::now(), true, |_| Err("unused".into()));
        assert_eq!(flushed, Flushed::Idle);
        assert_eq!(flag, None);
        assert_eq!(stored, ui_state::UiState::default());
        assert_eq!(last_saved, state_to_save(&app, None, &stored));
    }

    #[test]
    fn a_failed_clear_keeps_the_pending_layout_the_flag_and_the_stored_state() {
        // Arrange
        let mut app = App::new(Range::Today);

        // Act
        let (effect, mut autosave, flag, stored, last_saved) =
            finish_reset(&mut app, Some(Range::Today), Err("locked".into()));

        // Assert
        let flushed = autosave.flush(Instant::now(), true, |_| Ok(()));
        assert_eq!(flushed, Flushed::Saved);
        assert_eq!(effect, Effect::None);
        assert_eq!(flag, Some(Range::Today));
        assert_eq!(stored, saved(Some("30d")));
        assert_eq!(last_saved, saved(Some("30d")));
    }

    fn usage_event(session: &str) -> crate::UsageEvent {
        crate::UsageEvent {
            event_id: format!("{session}-1"),
            timestamp: 1_788_400_000,
            session_id: session.into(),
            agent: "claude-code".into(),
            ..crate::UsageEvent::default()
        }
    }

    fn db_without_session_state(tag: &str) -> std::path::PathBuf {
        let path = store(tag).join("usage.db");
        let conn = crate::db::open_db(&path).unwrap();
        crate::db::upsert_usage_event(&conn, &usage_event("old")).unwrap();
        conn.execute_batch("DROP TABLE session_state; PRAGMA user_version = 6;")
            .unwrap();
        drop(conn);
        path
    }

    fn user_version(path: &std::path::Path) -> i64 {
        let conn = crate::util::store::Connection::open_with_flags(
            path,
            crate::util::store::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        conn.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn a_database_made_by_open_db_gives_its_sessions() {
        // Arrange
        let path = store("read-sessions-ok").join("usage.db");
        let conn = crate::db::open_db(&path).unwrap();
        crate::db::upsert_usage_event(&conn, &usage_event("s1")).unwrap();
        drop(conn);

        // Act
        let (records, _) = read_sessions(&path).unwrap();

        // Assert
        let ids: Vec<_> = records.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["s1"]);
    }

    #[test]
    fn no_database_file_is_an_error_and_creates_nothing() {
        // Arrange
        let path = store("read-sessions-missing").join("usage.db");

        // Act
        let got = read_sessions(&path);

        // Assert
        assert!(got.is_err());
        assert!(!path.exists());
    }

    #[test]
    fn a_database_without_session_state_gives_the_sessions_from_usage() {
        // Arrange
        let path = db_without_session_state("read-sessions-old");

        // Act
        let (records, _) = read_sessions(&path).unwrap();

        // Assert
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, "old");
        assert_eq!(records[0].agent, "claude-code");
        assert_eq!(records[0].state, None);
    }

    #[test]
    fn reading_an_older_schema_changes_neither_its_version_nor_its_bytes() {
        // Arrange
        let path = db_without_session_state("read-sessions-untouched");
        let before = std::fs::read(&path).unwrap();

        // Act
        read_sessions(&path).unwrap();

        // Assert
        assert_eq!(user_version(&path), 6);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_file_that_is_not_a_database_is_an_error_not_a_fallback() {
        // Arrange
        let dir = store("read-sessions-garbage");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.db");
        std::fs::write(&path, b"this is not a sqlite database, only text padding").unwrap();

        // Act
        let got = read_sessions(&path);

        // Assert
        assert!(got.is_err());
    }
}
