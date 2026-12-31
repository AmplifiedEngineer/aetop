// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `aetop` commands' shared steps: resolve where the local data
//! lives, ingest incrementally, render.

use super::db::{load_tool_events, load_usage_events, open_db};
use super::harness;
use super::ingest::IngestStats;
use super::limits_source;
use super::query::Range;
use super::read_progress::ReadProgress;
use super::summary;
use super::UsageEvent;
use crate::util::store::Connection;
use std::path::{Path, PathBuf};

/// The variable that moves Claude Code's folder.
const CLAUDE_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";
const CLAUDE_DIR: &str = ".claude";

/// Claude Code's folder: `CLAUDE_CONFIG_DIR` when set, else `~/.claude`. The
/// variable belongs to the real home, so any other home ignores it.
pub fn claude_dir(home: &Path) -> PathBuf {
    let moved = (home == super::util::paths::home_dir())
        .then(|| std::env::var_os(CLAUDE_DIR_VAR))
        .flatten();
    claude_dir_from(home, moved.as_deref().map(Path::new))
}

/// [`claude_dir`] with the variable's value given.
pub fn claude_dir_from(home: &Path, moved: Option<&Path>) -> PathBuf {
    moved
        .filter(|dir| dir.is_absolute())
        .map_or_else(|| home.join(CLAUDE_DIR), Path::to_path_buf)
}

/// Where Claude Code's and Codex's data and the usage store live for one home.
#[derive(Clone)]
pub struct Paths {
    /// The home folder everything else is under.
    pub home: PathBuf,
    pub claude_projects: PathBuf,
    pub claude_json: PathBuf,
    pub codex_sessions: PathBuf,
    pub db: PathBuf,
    /// The refreshed price list, which may not exist yet.
    pub price_cache: PathBuf,
}

impl Paths {
    pub fn from_home(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            claude_projects: home.join(".claude").join("projects"),
            claude_json: home.join(".claude.json"),
            codex_sessions: home.join(".codex").join("sessions"),
            db: super::data::usage_db(home),
            price_cache: super::data::cache_dir(home).join(super::data::PRICE_CACHE_FILE),
        }
    }

    pub fn real() -> Self {
        let paths = Self::from_home(&super::util::paths::home_dir());
        let config = std::env::var_os(CLAUDE_DIR_VAR).filter(|v| !v.is_empty());
        paths.with_claude_dir(config.map(PathBuf::from).as_deref())
    }

    /// Reads Claude Code history from `dir` when it is set: Claude Code keeps
    /// its history there instead of in `~/.claude` under `CLAUDE_CONFIG_DIR`.
    pub fn with_claude_dir(mut self, dir: Option<&Path>) -> Self {
        if let Some(dir) = dir {
            self.claude_projects = dir.join("projects");
            self.claude_json = dir.join(".claude.json");
        }
        self
    }
}

/// Ingests new transcript events into the store and returns what was added.
/// Blocks until done. A first read of a large history that runs past two
/// seconds says how far it is on stderr, as a file count.
pub fn ingest_new(paths: &Paths) -> Result<(Connection, IngestStats), String> {
    let conn = open_db(&paths.db)?;
    let started = std::time::Instant::now();
    let mut shown = false;
    let stats = ingest_into(paths, &conn, &mut |done, total| {
        if started.elapsed() >= std::time::Duration::from_secs(2)
            && total > 0
            && !crate::say::is_held()
        {
            eprint!("\rindexing {done}/{total} files");
            shown = true;
        }
        true
    })?;
    if shown {
        eprintln!();
    }
    Ok((conn, stats))
}

/// The steps of `ingest_new` on an open store. `on_batch(done, total)` reports
/// the first-run backfill after each committed batch.
pub fn ingest_into(
    paths: &Paths,
    conn: &Connection,
    on_batch: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<IngestStats, String> {
    ingest_added(paths, conn, &mut ReadProgress::default(), on_batch)
}

/// [`ingest_into`] for a process that ingests again and again: it reads only
/// what was added since the pass that left `progress`.
pub fn ingest_added(
    paths: &Paths,
    conn: &Connection,
    progress: &mut ReadProgress,
    on_batch: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<IngestStats, String> {
    let mut stats = IngestStats::default();
    for harness in harness::registry() {
        let ingested = harness.ingest(paths, conn, progress, on_batch)?;
        stats.add(&ingested);
    }
    // Telemetry never changes the totals; a failure here leaves transcripts as the source.
    let _ = super::agent_names::resolve_new_custom(conn, &paths.claude_projects, progress);
    Ok(stats)
}

/// The account key behind an `--account` value, or `None` without the flag.
/// Errors when no event carries the key, so a typo never reads as an empty report.
pub fn resolve_account(conn: &Connection, input: Option<&str>) -> Result<Option<String>, String> {
    let Some(input) = input else {
        return Ok(None);
    };
    let key = super::account_store::resolve(conn, input)?;
    if !super::account_store::has_events(conn, &key)? {
        return Err(format!(
            "no usage is recorded for the account `{input}`; run `aetop account list` to see the accounts"
        ));
    }
    Ok(Some(key))
}

/// The text report. `range` is `None` for every recorded session, `account`
/// an account key or name that keeps only that account's events.
pub fn run_summary(
    paths: &Paths,
    range: Option<Range>,
    now: i64,
    account: Option<&str>,
) -> Result<String, String> {
    let (conn, _) = ingest_new(paths)?;
    let key = resolve_account(&conn, account)?;
    let mut usage = load_usage_events(&conn)?;
    super::tui::account::keep(&mut usage, key.as_deref());
    let mut tools = load_tool_events(&conn)?;
    super::tui::account::keep_tools(&mut tools, key.as_deref());
    let mask_on = super::tui::start_mask_account(&super::util::paths::home_dir());
    let choices: Vec<(String, String)> = if mask_on || key.is_some() {
        super::account_store::accounts(&conn)?
            .into_iter()
            .map(|a| (a.key, a.name))
            .collect()
    } else {
        Vec::new()
    };
    let mask = mask_on.then_some(choices.as_slice());
    let mut text = match range {
        Some(range) => summary::render_range(&usage, &tools, range, now, mask),
        None => summary::render(&usage, &tools, mask),
    };
    if let Some(key) = &key {
        let shown = super::account_store::display(&choices, key);
        let shown = if mask.is_some() {
            super::account_store::header_label(key, &shown, &choices)
        } else {
            shown
        };
        let at = text.find('\n').map_or(text.len(), |i| i + 1);
        text.insert_str(at, &format!("Account: {shown}\n"));
    }
    if !usage.is_empty() {
        text.push_str(&limits_source::summary_section(
            &limit_sources(
                paths,
                &conn,
                limits_source::events_since(now, super::entry::configured_week_start()),
                now,
            ),
            &usage,
            now,
            super::entry::configured_week_start(),
        ));
    }
    Ok(text)
}

/// The stored plan limits, the manual budgets from the config and what
/// Claude Code caches in its config file.
///
/// The 429 times from `since` through `now` come from the usage store and are
/// left empty when it cannot be read: the marker is a hint, never an error.
/// The window readings for the burn-ups come from the `limits` table.
pub fn limit_sources(
    paths: &Paths,
    conn: &Connection,
    since: i64,
    now: i64,
) -> limits_source::Sources {
    let mut sources =
        limits_source::Sources::load(&paths.claude_json, &super::util::paths::home_dir());
    // The table keeps a week, the longest window a burn-up draws.
    sources.history = super::limits::store::history_rows(
        conn,
        super::harness::claude_code::ID,
        now.saturating_sub(super::limits::store::LIMITS_KEEP_SECONDS),
    )
    .unwrap_or_default();
    sources.rate_limited = super::telemetry_db::rate_limited_at(conn, since, now.saturating_add(1))
        .unwrap_or_default();
    // Only Claude Code's windows have a place in the budget view today.
    sources.readings = super::limits::store::fresh_rows(conn, super::harness::claude_code::ID, now)
        .unwrap_or_default();
    sources
}

/// The `limits` object of `--json`. `events` must reach back to
/// `limits_source::events_since`.
pub fn limits_json(
    paths: &Paths,
    conn: &Connection,
    events: &[UsageEvent],
    now: i64,
) -> serde_json::Value {
    limits_source::report_json(
        &limit_sources(
            paths,
            conn,
            limits_source::events_since(now, super::entry::configured_week_start()),
            now,
        ),
        events,
        now,
        super::entry::configured_week_start(),
    )
}

#[cfg(test)]
mod claude_dir_tests {
    use super::*;

    #[test]
    fn a_claude_config_dir_moves_the_transcripts_and_the_account_file() {
        let base = Paths::from_home(Path::new("/fake/home"));
        let moved = base.clone().with_claude_dir(Some(Path::new("/fake/cfg")));
        assert_eq!(moved.claude_projects, Path::new("/fake/cfg/projects"));
        assert_eq!(moved.claude_json, Path::new("/fake/cfg/.claude.json"));
        assert_eq!(moved.db, base.db);
        let same = base.clone().with_claude_dir(None);
        assert_eq!(same.claude_projects, base.claude_projects);
    }
}

#[cfg(test)]
mod limit_reading_tests {
    use super::*;
    use crate::limits::store::{insert, HistoryReading, LimitRow, Source, Window};
    use crate::limits::LimitPeriod;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn the_dashboard_sources_carry_the_fresh_claude_code_readings() {
        // Arrange
        let paths = crate::util::scratch_paths("limit-readings");
        let conn = crate::db::open_db(&paths.db).unwrap();
        let reading = |harness: &str, read_at: i64| LimitRow {
            harness: harness.to_string(),
            window: Window::FiveHour,
            source: Source::Probe,
            used_percent: 40.0,
            resets_at: NOW + 3_600,
            read_at,
        };
        insert(&conn, &reading("claude-code", NOW - 60)).unwrap();
        insert(&conn, &reading("claude-code", NOW - 3_600)).unwrap();
        insert(&conn, &reading("codex", NOW - 30)).unwrap();

        // Act
        let sources = limit_sources(&paths, &conn, 0, NOW);

        // Assert
        assert_eq!(sources.readings, vec![reading("claude-code", NOW - 60)]);
    }

    #[test]
    fn ingesting_codex_rollouts_stores_their_fresh_limit_readings() {
        // Arrange
        let paths = crate::util::scratch_paths("codex-limits-ingest");
        let now = crate::util::time::now_secs();
        let day = paths.codex_sessions.join("2026/12/10");
        std::fs::create_dir_all(&day).unwrap();
        let reading = |read_at: i64| {
            format!(
                r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"primary":{{"used_percent":30.0,"window_minutes":300,"resets_at":{}}}}}}}}}"#,
                crate::util::time::iso_utc(read_at),
                now + 3_600
            )
        };
        let name = "rollout-2026-12-10T09-00-00-0199bbbb-0000-7000-8000-000000000009.jsonl";
        std::fs::write(day.join(name), reading(now - 60) + "\n").unwrap();
        let conn = crate::db::open_db(&paths.db).unwrap();

        // Act
        ingest_into(&paths, &conn, &mut |_, _| true).unwrap();

        // Assert
        let shown = crate::limits::store::fresh_rows(&conn, "codex", now).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].used_percent, 30.0);
    }

    #[test]
    fn ingesting_a_rollout_whose_reading_is_old_stores_nothing() {
        // Arrange
        let paths = crate::util::scratch_paths("codex-limits-ingest-old");
        let now = crate::util::time::now_secs();
        let day = paths.codex_sessions.join("2026/12/10");
        std::fs::create_dir_all(&day).unwrap();
        let old = crate::util::time::iso_utc(now - 3_600);
        let line = format!(
            r#"{{"timestamp":"{old}","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"primary":{{"used_percent":30.0,"window_minutes":300,"resets_at":{}}}}}}}}}"#,
            now + 3_600
        );
        let name = "rollout-2026-12-10T09-00-00-0199bbbb-0000-7000-8000-000000000008.jsonl";
        std::fs::write(day.join(name), line + "\n").unwrap();
        let conn = crate::db::open_db(&paths.db).unwrap();

        // Act
        ingest_into(&paths, &conn, &mut |_, _| true).unwrap();

        // Assert
        let stored: i64 = conn
            .query_row("SELECT COUNT(*) FROM limits", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, 0);
    }

    #[test]
    fn the_burn_up_history_holds_the_stored_claude_code_readings_oldest_first() {
        // Arrange
        let paths = crate::util::scratch_paths("limit-history");
        let conn = crate::db::open_db(&paths.db).unwrap();
        let weekly = |harness: &str, used_percent: f64, read_at: i64| LimitRow {
            harness: harness.to_string(),
            window: Window::SevenDay,
            source: Source::Probe,
            used_percent,
            resets_at: NOW + 86_400,
            read_at,
        };
        for row in [
            weekly("claude-code", 30.0, NOW - 60),
            weekly("claude-code", 10.0, NOW - 7_200),
            weekly("claude-code", 20.0, NOW - 3_600),
            weekly("codex", 99.0, NOW - 30),
            weekly("claude-code", 1.0, NOW - 7 * 86_400 - 1),
        ] {
            insert(&conn, &row).unwrap();
        }

        // Act
        let sources = limit_sources(&paths, &conn, 0, NOW);

        // Assert
        assert_eq!(
            sources.history,
            [NOW - 7_200, NOW - 3_600, NOW - 60]
                .iter()
                .zip([10.0, 20.0, 30.0])
                .map(|(&read_at, used_percent)| HistoryReading {
                    period: LimitPeriod::SevenDay,
                    read_at,
                    used_percent,
                    resets_at: NOW + 86_400,
                })
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_burn_up_history_of_an_empty_table_is_empty() {
        // Arrange
        let paths = crate::util::scratch_paths("limit-history-empty");
        let conn = crate::db::open_db(&paths.db).unwrap();

        // Act
        let sources = limit_sources(&paths, &conn, 0, NOW);

        // Assert
        assert!(sources.history.is_empty());
    }
}

#[cfg(test)]
mod claude_folder_tests {
    use super::*;

    #[test]
    fn a_moved_folder_wins_and_a_relative_one_is_ignored() {
        let home = std::env::temp_dir().join("home-u");
        let home = home.as_path();
        let elsewhere = std::env::temp_dir().join("elsewhere");
        assert_eq!(claude_dir_from(home, None), home.join(".claude"));
        assert_eq!(
            claude_dir_from(home, Some(elsewhere.as_path())),
            elsewhere.as_path()
        );
        assert_eq!(
            claude_dir_from(home, Some(Path::new("rel"))),
            home.join(".claude")
        );
    }
}
