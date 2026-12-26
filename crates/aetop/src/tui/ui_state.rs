// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What aetop remembers between runs: the selected tab, the range, the chart
//! and breakdown views, the sort of each table and the filter. Only the
//! screen setup is stored, never data. The value is one line of JSON in the
//! `usage.ui.state` config key, written by aetop. A missing,
//! unreadable or odd value gives the defaults; a bad part is dropped alone.

use super::app::{ProjectsView, SpendView};
use super::machine::MachineSel;
use super::sort::{Panel, Sort, PANELS};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

/// The key that holds the state.
pub const KEY: &str = "usage.ui.state";

/// The longest filter that is stored, in characters.
const MAX_FILTER: usize = 64;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiState {
    /// The selected tab, by name so a reordered layout keeps the choice.
    pub tab: Option<String>,
    /// A range name such as `week` or `30d`.
    pub range: Option<String>,
    pub spend_view: Option<SpendView>,
    pub projects_view: Option<ProjectsView>,
    /// Column and direction of each table, in `PANELS` order.
    pub sorts: Vec<Option<Sort>>,
    pub filter: Option<String>,
    pub machine: Option<MachineSel>,
}

impl UiState {
    pub fn to_text(&self) -> String {
        let sorts: Vec<Value> = PANELS
            .iter()
            .enumerate()
            .map(|(i, _)| match self.sorts.get(i).copied().flatten() {
                Some(s) => json!([s.col, s.desc]),
                None => Value::Null,
            })
            .collect();
        json!({
            "tab": self.tab,
            "range": self.range,
            "spend": self.spend_view.map(|v| v.name()),
            "projects": self.projects_view.map(|v| v.name()),
            "sorts": sorts,
            "filter": self.filter,
            "machine": self.machine.as_ref().map(MachineSel::to_text),
        })
        .to_string()
    }

    /// Reads a stored value. Never fails: whatever cannot be read is left out.
    pub fn parse(text: &str) -> UiState {
        let Ok(doc) = serde_json::from_str::<Value>(text) else {
            return UiState::default();
        };
        let word = |key: &str| doc.get(key).and_then(Value::as_str).map(str::to_string);
        let sorts = doc
            .get("sorts")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .take(PANELS.len())
                    .map(|item| {
                        let pair = item.as_array()?;
                        let col = usize::try_from(pair.first()?.as_u64()?).ok()?;
                        Some(Sort::new(col, pair.get(1)?.as_bool()?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        UiState {
            tab: word("tab").filter(|t| !t.is_empty()),
            range: word("range"),
            spend_view: word("spend").and_then(|n| find_spend(&n)),
            projects_view: word("projects").and_then(|n| find_projects(&n)),
            sorts,
            filter: word("filter").map(|f| f.chars().take(MAX_FILTER).collect()),
            machine: word("machine").map(|m| MachineSel::parse(&m)),
        }
    }

    /// The sort stored for `panel`, when it is one the panel accepts.
    pub fn sort_for(&self, panel: Panel, compared: bool) -> Option<Sort> {
        let sort = self.sorts.get(panel.index()).copied().flatten()?;
        panel.sortable(compared).contains(&sort.col).then_some(sort)
    }
}

/// The view named `name`, found by stepping `next` once around the cycle.
fn find_view<T: Copy + PartialEq>(
    start: T,
    next: impl Fn(T) -> T,
    name: impl Fn(T) -> &'static str,
    wanted: &str,
) -> Option<T> {
    let mut view = start;
    loop {
        if name(view) == wanted {
            return Some(view);
        }
        view = next(view);
        if view == start {
            return None;
        }
    }
}

fn find_spend(wanted: &str) -> Option<SpendView> {
    find_view(
        SpendView::default(),
        SpendView::next,
        SpendView::name,
        wanted,
    )
}

fn find_projects(wanted: &str) -> Option<ProjectsView> {
    find_view(
        ProjectsView::default(),
        ProjectsView::next,
        ProjectsView::name,
        wanted,
    )
}

/// The stored state for the user at `home`.
pub fn load(home: &Path) -> UiState {
    crate::config::resolve(home, KEY)
        .and_then(|v| v.as_str().map(UiState::parse))
        .unwrap_or_default()
}

/// Stores `state`. Quiet on failure: losing the screen setup must never
/// disturb the view.
pub fn save(home: &Path, state: &UiState) {
    let _ = crate::config::save_app(home, KEY, &Value::from(state.to_text()));
}

/// Stores the layout text; empty text goes back to the default tabs.
pub fn save_layout(home: &Path, text: &str) -> Result<(), String> {
    crate::config::save_app(home, "usage.ui.layout", &Value::from(text))
}

/// Puts the layout and the screen setup back to the defaults by storing the
/// empty value, which already means the default. The screen setup goes first,
/// so a failure never leaves the screen showing a layout that is no longer
/// stored. Only these two keys are written.
pub fn reset(home: &Path) -> Result<(), String> {
    reset_with(
        || save_layout(home, ""),
        || crate::config::save_app(home, KEY, &Value::from("")),
    )
}

fn reset_with(
    clear_layout: impl FnOnce() -> Result<(), String>,
    clear_state: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    clear_state().map_err(|e| format!("{e}, nothing changed"))?;
    clear_layout().map_err(|e| format!("{e}; the screen setting was already cleared"))
}

/// How soon after a write the next one may follow.
const WRITE_EVERY: Duration = Duration::from_millis(200);

/// What a flush tells the user.
#[derive(Debug, PartialEq, Eq)]
pub enum Flushed {
    /// Nothing was written.
    Idle,
    /// The layout was stored.
    Saved,
    /// A write failed. Said once for a run of failures; the layout stays
    /// pending and a due flush retries it.
    Failed(String),
}

/// The layout text waiting to be stored. Changes arrive faster than they need
/// writing, so only the newest text is kept and it is written at most every
/// 200 ms, and at once when the editor closes or the program quits.
#[derive(Debug, Default)]
pub struct Autosave {
    dirty: Option<String>,
    last_write: Option<Instant>,
    failing: bool,
}

/// The message for a layout that could not be written.
fn not_saved(why: &str) -> String {
    format!("Layout not saved: {why}")
}

impl Autosave {
    /// Drops the pending text, for when the layout is reset to the default.
    pub fn discard(&mut self) {
        self.dirty = None;
    }

    /// Remembers `text` as the layout to store, replacing an older one.
    pub fn push(&mut self, text: String) {
        self.dirty = Some(text);
    }

    /// Writes the pending text through `write` when it is due: 200 ms after
    /// the last write, or at once with `force`. A write that just failed is
    /// retried only when the 200 ms are up, so a store that stays broken is
    /// not hammered on every pass of the loop.
    pub fn flush(
        &mut self,
        now: Instant,
        force: bool,
        write: impl FnOnce(&str) -> Result<(), String>,
    ) -> Flushed {
        if self.dirty.is_none() {
            return Flushed::Idle;
        }
        let waiting = self
            .last_write
            .is_some_and(|at| now.duration_since(at) < WRITE_EVERY);
        if waiting && !(force && !self.failing) {
            return Flushed::Idle;
        }
        let Some(text) = self.dirty.clone() else {
            return Flushed::Idle;
        };
        self.last_write = Some(now);
        match write(&text) {
            Err(e) => {
                let first = !self.failing;
                self.failing = true;
                if first {
                    Flushed::Failed(not_saved(&e))
                } else {
                    Flushed::Idle
                }
            }
            Ok(()) => {
                self.dirty = None;
                self.failing = false;
                Flushed::Saved
            }
        }
    }

    /// Writes what is still pending, once, at the end of the run. Gives the
    /// message to show when that write fails.
    pub fn finish(&mut self, write: impl FnOnce(&str) -> Result<(), String>) -> Option<String> {
        let text = self.dirty.take()?;
        write(&text).err().map(|e| not_saved(&e))
    }
}

/// The stored layout text and the layout it gives, with a message when the
/// stored text is invalid.
pub fn load_layout(home: &Path) -> (super::layout::Layout, Option<String>) {
    let stored = crate::config::stored_raw(home, "usage.ui.layout");
    super::layout::Layout::from_stored(stored.as_ref().and_then(Value::as_str))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> UiState {
        UiState {
            tab: Some("Numbers".into()),
            range: Some("30d".into()),
            spend_view: Some(SpendView::Daily),
            projects_view: Some(ProjectsView::Agents),
            sorts: vec![
                None,
                None,
                Some(Sort::new(1, false)),
                None,
                None,
                None,
                None,
            ],
            filter: Some("alpha".into()),
            machine: Some(MachineSel::Key("m-2".into())),
        }
    }

    #[test]
    fn a_corrupt_machine_pick_falls_back_to_this_machine() {
        for text in [
            r#"{"machine":"???"}"#,
            r#"{"machine":"key:"}"#,
            r#"{"machine":7}"#,
        ] {
            let state = UiState::parse(text);
            assert_ne!(
                state.machine,
                Some(MachineSel::All),
                "{text} must not widen the scope"
            );
            assert!(
                matches!(state.machine, None | Some(MachineSel::This)),
                "{text}"
            );
        }
        assert_eq!(UiState::parse("not json").machine, None);
    }

    #[test]
    fn the_state_round_trips_through_its_text() {
        let state = sample();

        let back = UiState::parse(&state.to_text());

        assert_eq!(back, state);
    }

    #[test]
    fn text_that_is_not_json_gives_the_defaults() {
        assert_eq!(UiState::parse("not json"), UiState::default());
        assert_eq!(UiState::parse(""), UiState::default());
        assert_eq!(UiState::parse("[1,2]"), UiState::default());
    }

    #[test]
    fn a_bad_part_is_dropped_and_the_rest_is_kept() {
        let state = UiState::parse(r#"{"tab":"Charts","spend":"nope","sorts":"x","range":5}"#);

        assert_eq!(state.tab.as_deref(), Some("Charts"));
        assert_eq!(state.spend_view, None);
        assert_eq!(state.range, None);
        assert!(state.sorts.is_empty());
    }

    #[test]
    fn a_sort_column_the_panel_does_not_have_is_ignored() {
        let mut state = sample();
        state.sorts[Panel::Models.index()] = Some(Sort::new(99, true));

        assert_eq!(state.sort_for(Panel::Models, false), None);
    }

    #[test]
    fn a_long_filter_is_cut() {
        let long = "x".repeat(500);
        let text = json!({ "filter": long }).to_string();

        let state = UiState::parse(&text);

        assert_eq!(state.filter.unwrap().chars().count(), MAX_FILTER);
    }

    #[test]
    fn a_fresh_home_loads_the_defaults() {
        let home = crate::util::scratch_dir("ui-fresh");

        assert_eq!(load(&home), UiState::default());
    }

    #[test]
    fn saving_without_a_config_file_creates_it() {
        let home = crate::util::scratch_dir("ui-nostore");

        save(&home, &sample());

        assert_eq!(load(&home), sample());
    }

    #[test]
    fn a_saved_state_is_restored_on_the_next_load() {
        let home = crate::util::scratch_dir("ui-roundtrip");

        save(&home, &sample());

        assert_eq!(load(&home), sample());
    }

    #[test]
    fn an_invalid_stored_layout_falls_back_to_the_default_layout_and_says_why() {
        let home = crate::util::scratch_dir("ui-layout");
        crate::config::put_unchecked(&home, "usage.ui.layout", Value::from("A=bogus"));

        let (layout, warning) = load_layout(&home);

        assert_eq!(layout, super::super::layout::Layout::default());
        assert!(warning.is_some_and(|w| w.contains("bogus")));
    }

    fn store(tag: &str) -> std::path::PathBuf {
        crate::util::scratch_dir(tag)
    }

    #[test]
    fn a_saved_layout_is_read_back_on_the_next_load() {
        let home = store("ui-save-layout");

        save_layout(&home, "Money=spend;Live=live").unwrap();
        let (layout, warning) = load_layout(&home);

        assert!(warning.is_none());
        assert_eq!(layout.to_text(), "Money=spend;Live=live");
    }

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn ten_changes_inside_the_window_are_written_as_the_first_and_then_the_last() {
        // Arrange
        let start = Instant::now();
        let mut auto = Autosave::default();
        let mut written: Vec<String> = Vec::new();

        // Act
        for i in 0..10 {
            auto.push(format!("text {i}"));
            auto.flush(after(start, i * 10), false, |t| {
                written.push(t.to_string());
                Ok(())
            });
        }
        auto.flush(after(start, 250), false, |t| {
            written.push(t.to_string());
            Ok(())
        });

        // Assert
        assert_eq!(written, ["text 0", "text 9"]);
    }

    #[test]
    fn a_forced_flush_writes_at_once_and_an_empty_one_writes_nothing() {
        // Arrange
        let start = Instant::now();
        let mut auto = Autosave::default();
        auto.push("a".into());
        auto.flush(start, false, |_| Ok(()));
        auto.push("b".into());
        let mut written = Vec::new();

        // Act
        let forced = auto.flush(after(start, 1), true, |t| {
            written.push(t.to_string());
            Ok(())
        });
        let nothing = auto.flush(after(start, 2), true, |_| Err("unused".into()));

        // Assert
        assert_eq!((forced, nothing), (Flushed::Saved, Flushed::Idle));
        assert_eq!(written, ["b"]);
    }

    #[test]
    fn a_failed_write_keeps_the_text_and_the_next_success_clears_it() {
        // Arrange
        let start = Instant::now();
        let mut auto = Autosave::default();
        auto.push("a".into());

        // Act
        let failed = auto.flush(start, false, |_| Err("disk full".into()));
        let waiting = auto.flush(after(start, 50), false, |_| Ok(()));
        let retried = auto.flush(after(start, 300), false, |_| Ok(()));
        let after_success = auto.flush(after(start, 600), false, |_| Err("unused".into()));

        // Assert
        assert_eq!(
            failed,
            Flushed::Failed("Layout not saved: disk full".into())
        );
        assert_eq!(waiting, Flushed::Idle);
        assert_eq!(retried, Flushed::Saved);
        assert_eq!(after_success, Flushed::Idle);
    }

    #[test]
    fn a_forced_flush_does_not_hammer_a_store_that_keeps_failing() {
        // Arrange
        let start = Instant::now();
        let mut auto = Autosave::default();
        auto.push("a".into());
        let mut calls = 0;

        // Act
        let first = auto.flush(start, true, |_| {
            calls += 1;
            Err("locked".into())
        });
        let second = auto.flush(after(start, 1), true, |_| {
            calls += 1;
            Err("locked".into())
        });
        let later = auto.flush(after(start, 300), true, |_| {
            calls += 1;
            Err("locked".into())
        });

        // Assert
        assert_eq!(first, Flushed::Failed("Layout not saved: locked".into()));
        assert_eq!((second, later), (Flushed::Idle, Flushed::Idle));
        assert_eq!(calls, 2);
    }

    #[test]
    fn finish_writes_what_is_pending_once_and_reports_a_failure() {
        // Arrange
        let mut auto = Autosave::default();
        auto.push("a".into());

        // Act
        let failed = auto.finish(|_| Err("disk full".into()));
        let nothing_left = auto.finish(|_| Err("unused".into()));

        // Assert
        assert_eq!(failed, Some("Layout not saved: disk full".into()));
        assert_eq!(nothing_left, None);
    }

    #[test]
    fn resetting_the_layout_clears_the_saved_layout() {
        let home = store("ui-reset-layout");
        save_layout(&home, "Money=spend").unwrap();

        save_layout(&home, "").unwrap();

        assert_eq!(
            load_layout(&home).0,
            super::super::layout::Layout::default()
        );
    }

    #[test]
    fn a_reset_empties_the_layout_and_the_state_and_leaves_the_theme() {
        // Arrange
        let home = store("ui-reset-both");
        save_layout(&home, "Money=spend").unwrap();
        save(&home, &UiState::parse(r#"{"range":"30d"}"#));
        crate::config::save_app(&home, "usage.theme", &Value::from("dark")).unwrap();

        // Act
        let wrote = reset(&home);

        // Assert
        assert_eq!(wrote, Ok(()));
        assert_eq!(load(&home), UiState::default());
        assert_eq!(
            load_layout(&home).0,
            super::super::layout::Layout::default()
        );
        assert_eq!(
            crate::config::resolve(&home, "usage.theme").and_then(|v| v.as_str().map(String::from)),
            Some("dark".to_string())
        );
    }

    #[test]
    fn a_failed_state_write_stops_the_reset_before_the_layout_is_touched() {
        // Arrange
        let mut layout_calls = 0;

        // Act
        let result = reset_with(
            || {
                layout_calls += 1;
                Ok(())
            },
            || Err("locked".to_string()),
        );

        // Assert
        assert_eq!(result, Err("locked, nothing changed".to_string()));
        assert_eq!(layout_calls, 0);
    }

    #[test]
    fn a_failed_layout_write_names_the_setting_that_was_already_cleared() {
        // Arrange
        let state = || Ok(());

        // Act
        let result = reset_with(|| Err("locked".to_string()), state);

        // Assert
        let why = result.unwrap_err();
        assert!(why.contains("locked") && why.contains("screen setting was already cleared"));
    }

    #[test]
    fn a_reset_drops_the_pending_layout_text() {
        // Arrange
        let mut auto = Autosave::default();
        auto.push("Old=spend".into());

        // Act
        auto.discard();
        let flushed = auto.flush(Instant::now(), true, |_| Err("unused".into()));

        // Assert
        assert_eq!(flushed, Flushed::Idle);
    }

    #[test]
    fn saving_a_layout_without_a_config_file_creates_it() {
        let home = crate::util::scratch_dir("ui-save-nostore");

        save_layout(&home, "Money=spend").unwrap();

        assert!(crate::config::root(&home).join("config.json").is_file());
    }
}
