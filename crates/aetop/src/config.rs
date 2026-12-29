// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The settings: the keys, their defaults and the values they accept.
//! This module is the source of truth for them. They live in this tool's own
//! `~/.ae/aetop/config.json`, a nested JSON object, and `save_app` is
//! the one write.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// Every setting key.
pub const KEYS: &[&str] = &[
    "usage.theme",
    "usage.maskAccount",
    "usage.weekStart",
    "usage.timeZone",
    "usage.telemetry",
    "usage.priceRefresh",
    "usage.budget.monthlyUsd",
    "usage.budget.weeklyUsd",
    "usage.ui.layout",
    "usage.ui.state",
    HISTORY_DAYS_KEY,
    INSIGHTS_KEY,
    SYNC_INTERVAL_KEY,
    IDLE_MINUTES_KEY,
    CLAUDE_COMMAND_KEY,
    CLAUDE_INTERVAL_KEY,
];

/// Days a copy of each conversation is kept. 0 keeps none.
const HISTORY_DAYS_KEY: &str = "history.days";
const DEFAULT_HISTORY_DAYS: u64 = 30;

/// Whether a small model writes tips on the active sessions.
const INSIGHTS_KEY: &str = "insights.enabled";

/// Minutes between two syncs of the collector. 0 syncs only by command.
const SYNC_INTERVAL_KEY: &str = "sync.intervalMinutes";
const DEFAULT_SYNC_INTERVAL_MINUTES: u64 = 15;

/// Minutes of silence after which the collector stops. 0 means never.
const IDLE_MINUTES_KEY: &str = "collector.idleMinutes";
const DEFAULT_IDLE_MINUTES: u64 = 30;
const SECS_PER_MINUTE: u64 = 60;
/// The `claude` program the `/usage` probe runs; empty means look it up on the
/// search path.
const CLAUDE_COMMAND_KEY: &str = "limits.claude.command";
/// Minutes between two reads of Claude Code's limits while it is in use.
const CLAUDE_INTERVAL_KEY: &str = "limits.claude.intervalMinutes";
const DEFAULT_CLAUDE_INTERVAL_MINUTES: u64 = 5;
/// The longest read interval: three reads fit in the fresh window.
const MAX_CLAUDE_INTERVAL_MINUTES: u64 = crate::limits::store::LIMITS_FRESH_MINUTES as u64 / 3;

/// The built-in default of `key`, `None` for a key that is not a usage key.
pub fn default_value(key: &str) -> Option<Value> {
    Some(match key {
        "usage.theme" => Value::from("default"),
        "usage.maskAccount" => Value::from(true),
        "usage.weekStart" => Value::from("monday"),
        "usage.timeZone" => Value::from("local"),
        "usage.telemetry" | "usage.priceRefresh" => Value::from("auto"),
        "usage.budget.monthlyUsd" | "usage.budget.weeklyUsd" => Value::from(0),
        "usage.ui.layout" | "usage.ui.state" => Value::from(""),
        HISTORY_DAYS_KEY => Value::from(DEFAULT_HISTORY_DAYS),
        INSIGHTS_KEY => Value::from(true),
        SYNC_INTERVAL_KEY => Value::from(DEFAULT_SYNC_INTERVAL_MINUTES),
        IDLE_MINUTES_KEY => Value::from(DEFAULT_IDLE_MINUTES),
        CLAUDE_COMMAND_KEY => Value::from(""),
        CLAUDE_INTERVAL_KEY => Value::from(DEFAULT_CLAUDE_INTERVAL_MINUTES),
        _ => return None,
    })
}

/// The theme names, read from the theme list so a new theme is accepted.
static THEMES: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    crate::tui::theme::Theme::ALL
        .iter()
        .map(|theme| theme.name())
        .collect()
});

/// The accepted strings of an enum key.
pub fn allowed_values(key: &str) -> Option<&'static [&'static str]> {
    match key {
        "usage.theme" => Some(THEMES.as_slice()),
        "usage.weekStart" => Some(&["monday", "sunday", "saturday"]),
        "usage.timeZone" => Some(&["local", "utc"]),
        "usage.telemetry" | "usage.priceRefresh" => Some(&["auto", "off"]),
        _ => None,
    }
}

/// The longest `usage.ui.state` value.
pub const MAX_STATE_BYTES: usize = 4096;

/// `value` when it is valid for `key`, else the reason it is not.
pub fn validate(key: &str, value: &Value) -> Result<(), String> {
    if let Some(allowed) = allowed_values(key) {
        return match value.as_str() {
            Some(s) if allowed.contains(&s) => Ok(()),
            _ => Err(format!("valid values are: {}", allowed.join(", "))),
        };
    }
    match key {
        "usage.ui.layout" => match value.as_str() {
            Some("") => Ok(()),
            Some(text) => crate::tui::layout::Layout::parse(text).map(|_| ()),
            None => Err("expected text like Charts=spend,tokens|burnup;History=sessions".into()),
        },
        "usage.ui.state" => match value.as_str() {
            Some(text) if text.len() <= MAX_STATE_BYTES => Ok(()),
            _ => Err(format!("expected text of at most {MAX_STATE_BYTES} bytes")),
        },
        "usage.maskAccount" | INSIGHTS_KEY if value.is_boolean() => Ok(()),
        "usage.maskAccount" | INSIGHTS_KEY => Err("expected true or false".into()),
        CLAUDE_INTERVAL_KEY => match value.as_u64() {
            Some(minutes) if minutes > MAX_CLAUDE_INTERVAL_MINUTES => Err(format!(
                "at most {MAX_CLAUDE_INTERVAL_MINUTES} minutes, so a reading is still fresh after one missed read"
            )),
            Some(minutes) if minutes > 0 => Ok(()),
            _ => Err("expected a whole number of minutes, 1 or more".into()),
        },
        CLAUDE_COMMAND_KEY if value.is_string() => Ok(()),
        CLAUDE_COMMAND_KEY => Err("expected the path of the claude program, or empty".into()),
        HISTORY_DAYS_KEY if value.as_u64().is_some() => Ok(()),
        HISTORY_DAYS_KEY => Err("expected a whole number of days, 0 or more".into()),
        SYNC_INTERVAL_KEY if value.as_u64().is_some() => Ok(()),
        SYNC_INTERVAL_KEY => Err("expected a whole number of minutes, 0 or more".into()),
        IDLE_MINUTES_KEY if value.as_u64().is_some() => Ok(()),
        IDLE_MINUTES_KEY => Err("expected a whole number of minutes, 0 or more".into()),
        _ => match value.as_f64() {
            Some(n) if n >= 0.0 => Ok(()),
            _ => Err("expected a number of zero or more".into()),
        },
    }
}

/// How long the collector may sit with no heartbeat or telemetry batch, in
/// seconds, from `collector.idleMinutes`. 0 means never.
pub fn collector_idle_seconds(home: &Path) -> u64 {
    let minutes = resolve(home, IDLE_MINUTES_KEY)
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_IDLE_MINUTES);
    minutes.saturating_mul(SECS_PER_MINUTE)
}

/// Minutes between two syncs, from `sync.intervalMinutes`. 0 means never.
pub fn sync_interval_minutes(home: &Path) -> u64 {
    resolve(home, SYNC_INTERVAL_KEY)
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_SYNC_INTERVAL_MINUTES)
}

/// The days a copy of each conversation is kept, from `history.days`, and 0
/// for none.
pub fn history_days(home: &Path) -> u64 {
    resolve(home, HISTORY_DAYS_KEY)
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_HISTORY_DAYS)
}

/// Whether tips are written on the active sessions, from `insights.enabled`.
pub fn insights_enabled(home: &Path) -> bool {
    resolve(home, INSIGHTS_KEY)
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Seconds between two reads of Claude Code's limits, from
/// `limits.claude.intervalMinutes`.
pub fn claude_limits_interval_seconds(home: &Path) -> i64 {
    let minutes = resolve(home, CLAUDE_INTERVAL_KEY)
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_CLAUDE_INTERVAL_MINUTES);
    i64::try_from(minutes.saturating_mul(SECS_PER_MINUTE)).unwrap_or(i64::MAX)
}

/// The `claude` program from `limits.claude.command`, `None` when it is unset.
pub fn claude_command(home: &Path) -> Option<PathBuf> {
    resolve(home, CLAUDE_COMMAND_KEY)
        .and_then(|v| v.as_str().map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
}

/// The file holding every setting, as one nested JSON object.
const CONFIG_FILE: &str = "config.json";

/// `~/.ae/aetop`, where this tool keeps its settings and its data.
pub fn root(home: &Path) -> PathBuf {
    crate::util::paths::root_from(home)
}

fn config_path(home: &Path) -> PathBuf {
    root(home).join(CONFIG_FILE)
}

/// The parsed settings file. `None` when it does not exist.
fn load_doc(home: &Path) -> Result<Option<Value>, String> {
    let path = config_path(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(doc) if doc.is_object() => Ok(Some(doc)),
        Ok(_) => Err(format!("{} is not a JSON object", path.display())),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The value at the dotted `key` of `doc`.
pub(crate) fn lookup<'a>(doc: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(doc, |node, part| node.get(part))
}

/// Sets the dotted `key` of `doc`, replacing any non-object on the way.
pub(crate) fn insert(doc: &mut Value, key: &str, value: Value) {
    let mut node = doc;
    for part in key.split('.') {
        if !node.is_object() {
            *node = Value::Object(Default::default());
        }
        let Value::Object(map) = node else {
            return;
        };
        node = map.entry(part).or_insert(Value::Null);
    }
    *node = value;
}

/// The stored value of `key`, `None` when unset or unreadable. An unreadable
/// file is reported through `report`.
fn stored(home: &Path, key: &str, report: &mut dyn FnMut(&str)) -> Option<Value> {
    match load_doc(home) {
        Ok(doc) => doc.and_then(|doc| lookup(&doc, key).cloned()),
        Err(e) => {
            report(&format!("{e}; using default settings"));
            None
        }
    }
}

/// The stored value of `key` without validating it, so a caller can say why
/// an invalid value is ignored. `None` when nothing is stored.
pub fn stored_raw(home: &Path, key: &str) -> Option<Value> {
    stored(home, key, &mut |m| crate::say::notice_once(m))
}

/// The value of a key for the user at `home`: the stored value when it
/// is valid, else the default. `None` for a key that is not a setting.
pub fn resolve(home: &Path, key: &str) -> Option<Value> {
    resolve_reporting(home, key, &mut |m| crate::say::notice_once(m))
}

/// [`resolve`], sending each warning to `report`.
fn resolve_reporting(home: &Path, key: &str, report: &mut dyn FnMut(&str)) -> Option<Value> {
    let default = default_value(key)?;
    let Some(value) = stored(home, key, report) else {
        return Some(default);
    };
    match validate(key, &value) {
        Ok(()) => Some(value),
        Err(why) => {
            report(&format!("ignoring invalid value {value} for {key}: {why}"));
            Some(default)
        }
    }
}

/// Stores `value` for `key` without validating it, so a test can plant a bad one.
#[cfg(test)]
pub(crate) fn put_unchecked(home: &Path, key: &str, value: Value) {
    let mut doc = load_doc(home)
        .unwrap()
        .unwrap_or_else(|| Value::Object(Default::default()));
    insert(&mut doc, key, value);
    crate::util::atomic::ensure_private_dir(&root(home)).unwrap();
    std::fs::write(config_path(home), doc.to_string()).unwrap();
}

/// The value stored at the dotted `key`, `None` when unset. Unlike
/// [`stored_raw`], a file that cannot be read is an error, for a caller that
/// must not guess.
pub(crate) fn stored_strict(home: &Path, key: &str) -> Result<Option<Value>, String> {
    Ok(load_doc(home)?.and_then(|doc| lookup(&doc, key).cloned()))
}

/// Guards every read-modify-write of the settings file across threads and
/// processes.
const LOCK_FILE: &str = "config.lock";

/// Owner-only, like the settings file it guards.
#[cfg(unix)]
const LOCK_MODE: u32 = 0o600;

/// Opens the lock file, creating the root folder and the file when missing.
fn open_lock(home: &Path) -> Result<std::fs::File, String> {
    let path = root(home).join(LOCK_FILE);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(LOCK_MODE);
    }
    crate::util::atomic::ensure_private_dir(&root(home))
        .and_then(|()| options.open(&path))
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

/// Loads the settings document (an empty one when the file is missing), runs
/// `change` on it and writes it back, all under the lock so two writers never
/// lose each other's keys. A file that cannot be read is left alone and the
/// update fails. The lock drops when the lock file closes.
pub(crate) fn update(
    home: &Path,
    change: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<(), String> {
    let lock = open_lock(home)?;
    lock.lock()
        .map_err(|e| format!("cannot lock {}: {e}", root(home).join(LOCK_FILE).display()))?;
    let mut doc = load_doc(home)?.unwrap_or_else(|| Value::Object(Default::default()));
    change(&mut doc)?;
    write_doc(home, &doc)
}

/// Writes `value` at the dotted `key`, creating the file when it is missing.
/// A file that cannot be read is left alone and the write fails.
pub(crate) fn write_key(home: &Path, key: &str, value: &Value) -> Result<(), String> {
    update(home, |doc| {
        insert(doc, key, value.clone());
        Ok(())
    })
}

/// Removes the dotted `key` from `doc`, leaving the objects around it.
pub(crate) fn remove(doc: &mut Value, key: &str) {
    let (parents, leaf) = key.rsplit_once('.').unwrap_or(("", key));
    let holder = if parents.is_empty() {
        Some(doc)
    } else {
        parents
            .split('.')
            .try_fold(doc, |node, part| node.get_mut(part))
    };
    if let Some(map) = holder.and_then(Value::as_object_mut) {
        map.remove(leaf);
    }
}

fn write_doc(home: &Path, doc: &Value) -> Result<(), String> {
    let path = config_path(home);
    let text = serde_json::to_string_pretty(doc)
        .map_err(|e| format!("cannot encode {}: {e}", path.display()))?;
    crate::util::atomic::ensure_private_dir(&root(home))
        .and_then(|()| crate::util::atomic::write_atomic_private(&path, text + "\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Stores `value` for `key` in `config.json`, creating the file when it is
/// missing. A file that cannot be read is left alone and the write fails, so
/// a typo is never overwritten.
pub fn save_app(home: &Path, key: &str, value: &Value) -> Result<(), String> {
    default_value(key).ok_or_else(|| format!("{key} is not a usage key"))?;
    validate(key, value)?;
    write_key(home, key, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::scratch_dir;

    fn home(tag: &str) -> PathBuf {
        let h = scratch_dir(tag);
        std::fs::create_dir_all(root(&h)).unwrap();
        h
    }

    #[test]
    fn the_theme_setting_accepts_exactly_the_themes_there_are() {
        // Arrange
        let themes = crate::tui::theme::Theme::ALL.map(|theme| theme.name());

        // Act
        let allowed = allowed_values("usage.theme");

        // Assert
        assert_eq!(allowed, Some(themes.as_slice()));
    }

    #[test]
    fn a_failing_update_changes_nothing_and_releases_the_lock() {
        // Arrange
        let h = home("cfg-update-err");
        write_key(&h, "usage.theme", &Value::from("dark")).unwrap();
        let before = std::fs::read_to_string(config_path(&h)).unwrap();

        // Act
        let failed = update(&h, |doc| {
            insert(doc, "usage.theme", Value::from("light"));
            Err("refused".to_string())
        });
        let next = write_key(&h, "usage.weekStart", &Value::from("sunday"));

        // Assert
        assert_eq!(failed, Err("refused".to_string()));
        assert_eq!(next, Ok(()));
        let after = std::fs::read_to_string(config_path(&h)).unwrap();
        assert!(after.contains("\"dark\""), "{after}");
        assert!(!after.contains("light"), "{after}");
        assert_ne!(after, before);
    }

    #[test]
    fn defaults_apply_when_nothing_is_stored() {
        let h = home("cfg-none");
        assert_eq!(resolve(&h, "usage.theme"), Some(Value::from("default")));
        assert_eq!(resolve(&h, "usage.budget.weeklyUsd"), Some(Value::from(0)));
        assert_eq!(resolve(&h, "model.default"), None);
    }

    #[test]
    fn the_nested_file_is_read_and_unrelated_keys_are_ignored() {
        let h = home("cfg-file");
        std::fs::write(
            root(&h).join(CONFIG_FILE),
            r#"{"usage":{"weekStart":"sunday","budget":{"weeklyUsd":50}},"other":1}"#,
        )
        .unwrap();
        assert_eq!(resolve(&h, "usage.weekStart"), Some(Value::from("sunday")));
        assert_eq!(resolve(&h, "usage.budget.weeklyUsd"), Some(Value::from(50)));
        assert_eq!(resolve(&h, "usage.theme"), Some(Value::from("default")));
    }

    #[test]
    fn an_invalid_value_falls_back_to_the_default() {
        let h = home("cfg-invalid");
        put_unchecked(&h, "usage.theme", Value::from("neon"));
        put_unchecked(&h, "usage.budget.monthlyUsd", Value::from(-3));
        assert_eq!(resolve(&h, "usage.theme"), Some(Value::from("default")));
        assert_eq!(resolve(&h, "usage.budget.monthlyUsd"), Some(Value::from(0)));
    }

    #[test]
    fn a_corrupt_file_falls_back_to_defaults() {
        let h = home("cfg-corrupt-json");
        std::fs::write(root(&h).join(CONFIG_FILE), "{ not json").unwrap();
        assert_eq!(resolve(&h, "usage.theme"), Some(Value::from("default")));
    }

    #[test]
    fn every_key_has_a_valid_default() {
        for key in KEYS {
            let d = default_value(key).unwrap();
            assert!(validate(key, &d).is_ok(), "{key}");
        }
    }

    #[test]
    fn the_cut_settings_are_not_usage_keys_and_stored_values_are_ignored() {
        let h = home("cfg-cut");
        put_unchecked(&h, "usage.refreshSeconds", Value::from(30));
        for key in [
            "usage.refreshSeconds",
            "usage.telemetryRetentionDays",
            "usage.telemetryMaxRows",
            "usage.autoIngest",
            "usage.autoIngestMinutes",
        ] {
            assert_eq!(default_value(key), None, "{key}");
            assert_eq!(resolve(&h, key), None, "{key}");
        }
    }

    #[test]
    fn the_ui_keys_accept_good_text_and_refuse_bad_values() {
        let long = "x".repeat(MAX_STATE_BYTES + 1);
        let fits = "x".repeat(MAX_STATE_BYTES);

        assert!(validate("usage.ui.layout", &Value::from("Money=budget,models")).is_ok());
        assert!(validate("usage.ui.layout", &Value::from("A=bogus")).is_err());
        assert!(validate("usage.ui.layout", &Value::from(5)).is_err());
        assert!(validate("usage.ui.state", &Value::from(fits)).is_ok());
        assert!(validate("usage.ui.state", &Value::from(long)).is_err());
        assert!(validate("usage.ui.state", &Value::from(5)).is_err());
        assert!(validate("usage.maskAccount", &Value::from(true)).is_ok());
        assert!(validate("usage.maskAccount", &Value::from("yes")).is_err());
    }

    #[test]
    fn save_app_refuses_a_key_that_is_not_a_usage_key_or_a_bad_value() {
        let h = home("cfg-save-guard");

        let other = save_app(&h, "models.default", &Value::from("opus"));
        let bad = save_app(&h, "usage.ui.layout", &Value::from("A=bogus"));

        assert!(other.is_err());
        assert!(bad.is_err());
    }

    #[test]
    fn a_missing_file_gives_every_default_and_is_not_created_by_reading() {
        // Arrange
        let h = home("cfg-missing");

        // Act
        let got: Vec<_> = KEYS.iter().map(|k| resolve(&h, k)).collect();

        // Assert
        let want: Vec<_> = KEYS.iter().map(|k| default_value(k)).collect();
        assert_eq!(got, want);
        assert!(!config_path(&h).exists());
    }

    #[test]
    fn an_invalid_value_is_ignored_with_one_warning() {
        // Arrange
        let h = home("cfg-one-warning");
        put_unchecked(&h, "usage.theme", Value::from("neon"));
        let mut warnings = Vec::new();

        // Act
        let got = resolve_reporting(&h, "usage.theme", &mut |m| warnings.push(m.to_string()));

        // Assert
        assert_eq!(got, Some(Value::from("default")));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("neon") && warnings[0].contains("usage.theme"));
    }

    #[test]
    fn a_saved_value_is_read_back_and_the_file_is_nested_json() {
        // Arrange
        let h = home("cfg-roundtrip");

        // Act
        let wrote = save_app(&h, "usage.budget.monthlyUsd", &Value::from(200));
        save_app(&h, "usage.theme", &Value::from("dark")).unwrap();

        // Assert
        assert_eq!(wrote, Ok(()));
        assert_eq!(
            resolve(&h, "usage.budget.monthlyUsd"),
            Some(Value::from(200))
        );
        assert_eq!(resolve(&h, "usage.theme"), Some(Value::from("dark")));
        let doc: Value =
            serde_json::from_str(&std::fs::read_to_string(config_path(&h)).unwrap()).unwrap();
        assert_eq!(doc["usage"]["budget"]["monthlyUsd"], 200);
    }

    #[test]
    fn a_save_never_overwrites_a_file_it_cannot_read() {
        // Arrange
        let h = home("cfg-keep-corrupt");
        std::fs::write(config_path(&h), "{ not json").unwrap();

        // Act
        let wrote = save_app(&h, "usage.theme", &Value::from("dark"));

        // Assert
        assert!(wrote.is_err());
        assert_eq!(
            std::fs::read_to_string(config_path(&h)).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn a_read_during_the_write_pause_sees_the_old_value_in_full() {
        // Arrange
        let h = home("cfg-pause");
        save_app(&h, "usage.theme", &Value::from("dark")).unwrap();
        let (paused_tx, paused_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
        let writer_home = h.clone();
        let writer = std::thread::spawn(move || {
            crate::util::atomic::pause_before_rename(move || {
                paused_tx.send(()).unwrap();
                resume_rx.recv().unwrap();
            });
            save_app(&writer_home, "usage.theme", &Value::from("light")).unwrap();
        });
        paused_rx.recv().unwrap();

        // Act
        let during = resolve(&h, "usage.theme");
        resume_tx.send(()).unwrap();
        writer.join().unwrap();
        let after = resolve(&h, "usage.theme");

        // Assert
        assert_eq!(during, Some(Value::from("dark")));
        assert_eq!(after, Some(Value::from("light")));
    }

    const WRITER_THREADS: usize = 8;
    const WRITES_PER_THREAD: usize = 20;

    #[test]
    fn concurrent_writes_to_different_keys_all_land() {
        // Arrange
        let h = home("cfg-concurrent");

        // Act
        let writers: Vec<_> = (0..WRITER_THREADS)
            .map(|thread| {
                let h = h.clone();
                std::thread::spawn(move || {
                    for round in 0..WRITES_PER_THREAD {
                        write_key(&h, &format!("race.k{thread}"), &Value::from(round)).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }

        // Assert
        for thread in 0..WRITER_THREADS {
            assert_eq!(
                stored_strict(&h, &format!("race.k{thread}")).unwrap(),
                Some(Value::from(WRITES_PER_THREAD - 1)),
                "key k{thread}"
            );
        }
    }

    #[test]
    fn the_collector_idles_out_after_thirty_minutes_unless_the_setting_says_otherwise() {
        // Arrange
        let h = home("cfg-idle");

        // Act
        let by_default = collector_idle_seconds(&h);
        save_app(&h, "collector.idleMinutes", &Value::from(5)).unwrap();
        let set = collector_idle_seconds(&h);
        save_app(&h, "collector.idleMinutes", &Value::from(0)).unwrap();
        let never = collector_idle_seconds(&h);

        // Assert
        assert_eq!(by_default, 1800);
        assert_eq!(set, 300);
        assert_eq!(never, 0);
    }

    #[test]
    fn an_idle_setting_that_is_not_a_whole_number_of_minutes_is_refused_or_ignored() {
        // Arrange
        let h = home("cfg-idle-bad");

        // Act
        let refused: Vec<_> = [Value::from("soon"), Value::from(-1), Value::from(1.5)]
            .iter()
            .map(|v| save_app(&h, "collector.idleMinutes", v).is_err())
            .collect();
        put_unchecked(&h, "collector.idleMinutes", Value::from(1.5));

        // Assert
        assert_eq!(refused, [true, true, true]);
        assert_eq!(collector_idle_seconds(&h), 1800);
    }

    #[test]
    fn the_limits_poll_every_five_minutes_unless_the_setting_says_otherwise() {
        // Arrange
        let h = home("cfg-limits-interval");

        // Act
        let by_default = claude_limits_interval_seconds(&h);
        save_app(&h, "limits.claude.intervalMinutes", &Value::from(2)).unwrap();
        let set = claude_limits_interval_seconds(&h);

        // Assert
        assert_eq!(by_default, 300);
        assert_eq!(set, 120);
    }

    #[test]
    fn a_limits_interval_that_is_not_a_whole_number_of_minutes_above_zero_is_refused_or_ignored() {
        // Arrange
        let h = home("cfg-limits-interval-bad");

        // Act
        let too_long = Value::from(MAX_CLAUDE_INTERVAL_MINUTES + 1);
        let refused: Vec<_> = [
            Value::from("soon"),
            Value::from(0),
            Value::from(1.5),
            too_long,
        ]
        .iter()
        .map(|v| save_app(&h, "limits.claude.intervalMinutes", v).is_err())
        .collect();
        put_unchecked(&h, "limits.claude.intervalMinutes", Value::from(0));

        // Assert
        assert_eq!(refused, [true, true, true, true]);
        assert_eq!(claude_limits_interval_seconds(&h), 300);
    }
}
