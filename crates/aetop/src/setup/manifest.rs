// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The setup manifest: what `aetop setup` changed in a harness's files, so
//! `aetop uninstall` can put each change back. The encoding is pinned by
//! `docs/setup-manifest-v1.md`, so other programs can read it.
//!
//! Every edit follows the same steps, each logged by its entry's `state`:
//! back the file up (first edit of that file only), write the entry as
//! `pending`, edit the file atomically, mark the entry `applied`. A crash at
//! any step leaves a manifest that restore can still read.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::json_edit::JsonDoc;
use super::toml_edit::TomlDoc;
use super::Document;
use crate::util::atomic::{ensure_private_dir, write_atomic_private};
use crate::util::paths::root_from;
use crate::util::time::{Clock, SharedClock};

/// The only manifest layout this build reads and writes.
pub const VERSION: u32 = 1;

/// How a manifest names a file below the home folder.
const HOME_PREFIX: &str = "~/";
const MANIFEST_FILE: &str = "setup.json";
const BACKUPS_DIR: &str = "backups";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub entries: Vec<Entry>,
    /// The login service setup installed, so uninstall can remove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<crate::service::Kind>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: VERSION,
            entries: Vec::new(),
            service: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(flatten)]
    pub change: Change,
    pub owner: Owner,
    pub state: State,
    /// Set on the first entry of a file that did not exist before setup, so
    /// uninstall can delete it again once nothing else is left in it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub created_file: bool,
}

fn is_false(flag: &bool) -> bool {
    !flag
}

/// What one entry changed. `file` is the path below the home folder, written
/// with a leading `~/`; `key_path` is the chain of keys from the top of the
/// file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    /// One key's whole value. `accepted` holds earlier `written` values a
    /// crashed re-run may have left in the file, which restore treats like
    /// `written`.
    Value {
        file: String,
        format: Format,
        key_path: Vec<String>,
        prior: Prior,
        written: Value,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        accepted: Vec<Value>,
    },
    /// One element of the array at `key_path`, found again by the exact
    /// `command` it runs. Its `written` is the element itself.
    ArrayElement {
        file: String,
        format: Format,
        key_path: Vec<String>,
        command: String,
        written: Value,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Json,
    Toml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Owner {
    #[serde(rename = "aetop")]
    Aetop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Applied,
}

/// What a key held before setup. On disk a missing key is the object
/// `{"absent": true}`, which a real value never is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Value", into = "Value")]
pub enum Prior {
    Absent,
    Value(Value),
}

impl From<Prior> for Value {
    fn from(prior: Prior) -> Self {
        match prior {
            Prior::Absent => json!({ "absent": true }),
            Prior::Value(value) => value,
        }
    }
}

impl From<Value> for Prior {
    fn from(value: Value) -> Self {
        if value == json!({ "absent": true }) {
            Prior::Absent
        } else {
            Prior::Value(value)
        }
    }
}

impl Prior {
    fn from_current(current: Option<Value>) -> Self {
        current.map_or(Prior::Absent, Prior::Value)
    }

    fn as_current(&self) -> Option<&Value> {
        match self {
            Prior::Absent => None,
            Prior::Value(value) => Some(value),
        }
    }
}

/// Where in a file an entry's key sits.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub file: String,
    pub format: Format,
    pub key_path: Vec<String>,
}

impl Target {
    pub fn new(file: &str, format: Format, key_path: &[&str]) -> Self {
        Self {
            file: file.to_string(),
            format,
            key_path: key_path.iter().map(|k| (*k).to_string()).collect(),
        }
    }
}

/// An entry written as `pending` and the file text that still has to go to disk.
struct Pending {
    entry: usize,
    file: String,
    path: PathBuf,
    new_text: Option<String>,
}

/// The manifest and the home folder it edits. Every path is resolved below
/// `home`, so a test points it at a scratch folder and never reaches a real
/// harness file.
pub struct Setup {
    home: PathBuf,
    manifest: Manifest,
    clock: SharedClock,
}

impl Setup {
    /// Reads the manifest below `home`, or starts an empty one. A manifest
    /// that does not parse, or has another version, is an error: setup must
    /// not overwrite what it cannot read.
    pub fn open(home: &Path, clock: SharedClock) -> Result<Self, String> {
        let manifest = match fs::read_to_string(Self::manifest_path(home)) {
            Ok(text) => parse_manifest(&text)?,
            Err(e) if e.kind() == ErrorKind::NotFound => Manifest::default(),
            Err(e) => return Err(format!("failed to read {MANIFEST_FILE}: {e}")),
        };
        Ok(Self {
            home: home.to_path_buf(),
            manifest,
            clock,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Notes the login service in the manifest, and saves it.
    pub fn record_service(&mut self, kind: Option<crate::service::Kind>) -> Result<(), String> {
        self.manifest.service = kind;
        self.save()
    }

    /// The home folder every manifest path is below.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The value now at `target`, `None` when the key or the file is missing.
    /// A file that does not parse is an error, so a caller can stop before it
    /// changes anything.
    pub fn current_value(&self, target: &Target) -> Result<Option<Value>, String> {
        let path = resolve(&self.home, &target.file)?;
        let text = read_text(&path, &target.file)?;
        open_document(target.format, &text, &target.file)?.get(&target.key_path)
    }

    /// Whether setup itself wrote `value` at `target`, so a later run can set
    /// it again without asking.
    pub fn wrote(&self, target: &Target, value: &Value) -> bool {
        self.manifest.entries.iter().any(|entry| {
            matches!(&entry.change, Change::Value { file, key_path, written, accepted, .. }
                if *file == target.file
                    && *key_path == target.key_path
                    && (written == value || accepted.contains(value)))
        })
    }

    /// Where the manifest lives below `home`.
    pub fn manifest_path(home: &Path) -> PathBuf {
        root_from(home).join(MANIFEST_FILE)
    }

    /// Sets the key at `target` to `written`, recording what it held. A
    /// second call for the same key keeps the first call's `prior`, unless the
    /// key was changed by someone else in between: then that value is the prior.
    pub fn apply_value(
        &mut self,
        target: &Target,
        written: &Value,
        owner: Owner,
    ) -> Result<(), String> {
        match self.begin_value(target, written, owner)? {
            Some(pending) => self.commit(pending),
            None => Ok(()),
        }
    }

    /// Adds `element` to the array at `target`, unless an element running
    /// `command` is already there.
    pub fn apply_array_element(
        &mut self,
        target: &Target,
        command: &str,
        element: &Value,
        owner: Owner,
    ) -> Result<(), String> {
        match self.begin_element(target, command, element, owner)? {
            Some(pending) => self.commit(pending),
            None => Ok(()),
        }
    }

    /// Puts back every entry, latest first. Returns the lines to show the
    /// user: a key left alone, and an entry that could not be restored.
    pub fn restore_all(&self) -> Vec<String> {
        self.restore_reporting_failures().0
    }

    /// Like [`Self::restore_all`], and also returns the lines of the entries
    /// that could not be restored.
    pub fn restore_reporting_failures(&self) -> (Vec<String>, Vec<String>) {
        let mut lines = Vec::new();
        let mut failures = Vec::new();
        for entry in self.manifest.entries.iter().rev() {
            match restore_entry(&self.home, entry) {
                Ok(Some(line)) => lines.push(line),
                Ok(None) => {}
                Err(message) => {
                    failures.push(message.clone());
                    lines.push(message);
                }
            }
        }
        (lines, failures)
    }

    /// Deletes each file setup created, and its folder when that is left
    /// empty, unless something besides setup's own changes is in it now.
    /// Run after [`Self::restore_all`]. Returns the lines to show the user.
    pub fn remove_created_files(&self) -> Vec<String> {
        self.manifest
            .entries
            .iter()
            .filter(|entry| entry.created_file)
            .filter_map(|entry| match &entry.change {
                Change::Value { file, format, .. } | Change::ArrayElement { file, format, .. } => {
                    remove_if_blank(&self.home, file, *format).err()
                }
            })
            .collect()
    }

    /// The first half of an edit: backs the file up when it is the first
    /// entry for it, and writes the entry as `pending`. `None` when the file
    /// already holds what `written` says and its entry is applied.
    fn begin_value(
        &mut self,
        target: &Target,
        written: &Value,
        owner: Owner,
    ) -> Result<Option<Pending>, String> {
        let path = resolve(&self.home, &target.file)?;
        let text = read_text(&path, &target.file)?;
        let mut doc = open_document(target.format, &text, &target.file)?;
        let current = doc.get(&target.key_path)?;
        let known = self.position(|change| {
            matches!(change, Change::Value { file, key_path, .. }
                if *file == target.file && *key_path == target.key_path)
        });
        let kept = known.map(|i| &self.manifest.entries[i]);
        let changed_since = kept.is_some()
            && current
                .as_ref()
                .is_some_and(|value| !self.wrote(target, value));
        let (prior, accepted) = match kept.map(|e| &e.change) {
            _ if changed_since => (Prior::from_current(current.clone()), Vec::new()),
            Some(Change::Value {
                prior,
                written: old,
                accepted,
                ..
            }) => (prior.clone(), accepted_after(accepted, old, written)),
            _ => (Prior::from_current(current.clone()), Vec::new()),
        };
        if kept.is_some_and(|e| e.state == State::Applied) && current.as_ref() == Some(written) {
            return Ok(None);
        }
        doc.set(&target.key_path, written)?;
        let entry = Entry {
            change: Change::Value {
                file: target.file.clone(),
                format: target.format,
                key_path: target.key_path.clone(),
                prior,
                written: written.clone(),
                accepted,
            },
            owner: kept.map_or(owner, |e| e.owner),
            state: State::Pending,
            created_file: false,
        };
        let new_text = Some(doc.render()).filter(|rendered| *rendered != text);
        self.stage(known, entry, (&target.file, &path), new_text)
            .map(Some)
    }

    /// [`Self::begin_value`] for one element of an array.
    fn begin_element(
        &mut self,
        target: &Target,
        command: &str,
        element: &Value,
        owner: Owner,
    ) -> Result<Option<Pending>, String> {
        if target.format != Format::Json {
            return Err(format!(
                "{} cannot take an array element: only JSON files can",
                target.file
            ));
        }
        let path = resolve(&self.home, &target.file)?;
        let text = read_text(&path, &target.file)?;
        let mut doc = JsonDoc::parse(&text).map_err(|e| untouched(&target.file, &e))?;
        let known = self.position(|change| {
            matches!(change, Change::ArrayElement { file, key_path, command: c, .. }
                if *file == target.file && *key_path == target.key_path && c == command)
        });
        let present = doc.has_command(&target.key_path, command);
        let kept = known.map(|i| &self.manifest.entries[i]);
        if present && kept.is_none_or(|e| e.state == State::Applied) {
            return Ok(None);
        }
        if !present {
            doc.append_element(&target.key_path, element)?;
        }
        let entry = Entry {
            change: Change::ArrayElement {
                file: target.file.clone(),
                format: target.format,
                key_path: target.key_path.clone(),
                command: command.to_string(),
                written: element.clone(),
            },
            owner: kept.map_or(owner, |e| e.owner),
            state: State::Pending,
            created_file: false,
        };
        let new_text = (!present).then(|| doc.render());
        self.stage(known, entry, (&target.file, &path), new_text)
            .map(Some)
    }

    /// The second half: writes the file, then marks the entry `applied`.
    fn commit(&mut self, pending: Pending) -> Result<(), String> {
        if let Some(text) = &pending.new_text {
            write_target(&pending.path, &pending.file, text)?;
        }
        let entry = &mut self.manifest.entries[pending.entry];
        if let Change::Value { accepted, .. } = &mut entry.change {
            accepted.clear();
        }
        entry.state = State::Applied;
        self.save()
    }

    fn position(&self, is: impl Fn(&Change) -> bool) -> Option<usize> {
        self.manifest.entries.iter().position(|e| is(&e.change))
    }

    /// Backs the file up when no entry covers it yet, then saves `entry` as
    /// `pending` in place of the entry at `known`, or at the end.
    fn stage(
        &mut self,
        known: Option<usize>,
        entry: Entry,
        (file, path): (&str, &Path),
        new_text: Option<String>,
    ) -> Result<Pending, String> {
        let first_edit = self
            .manifest
            .entries
            .iter()
            .all(|e| e.change.file() != Some(file));
        if first_edit {
            self.back_up(path, file)?;
        }
        let index = match known {
            Some(i) => {
                let created_file = self.manifest.entries[i].created_file;
                self.manifest.entries[i] = Entry {
                    created_file,
                    ..entry
                };
                i
            }
            None => {
                self.manifest.entries.push(Entry {
                    created_file: first_edit && !path.exists(),
                    ..entry
                });
                self.manifest.entries.len() - 1
            }
        };
        self.save()?;
        Ok(Pending {
            entry: index,
            file: file.to_string(),
            path: path.to_path_buf(),
            new_text,
        })
    }

    /// Copies the file to `backups/<name>.<epoch>`. The copy is owner-only
    /// because a settings `env` block can hold secrets.
    fn back_up(&self, path: &Path, file: &str) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("failed to back up {file}: {e}");
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(failed(e)),
        };
        let dir = root_from(&self.home).join(BACKUPS_DIR);
        ensure_private_dir(&dir).map_err(failed)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let backup = dir.join(format!("{name}.{}", self.clock.now_secs()));
        write_atomic_private(&backup, bytes).map_err(failed)
    }

    /// The manifest holds `prior` and `written` values that can be collector
    /// tokens, so it is written owner-only.
    fn save(&self) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("failed to write {MANIFEST_FILE}: {e}");
        ensure_private_dir(&root_from(&self.home)).map_err(failed)?;
        let mut text = serde_json::to_string_pretty(&self.manifest)
            .map_err(|e| format!("failed to write {MANIFEST_FILE}: {e}"))?;
        text.push('\n');
        write_atomic_private(&Self::manifest_path(&self.home), text).map_err(failed)
    }
}

impl Change {
    fn file(&self) -> Option<&str> {
        match self {
            Change::Value { file, .. } | Change::ArrayElement { file, .. } => Some(file),
        }
    }
}

/// The values a re-run that replaces `old` with `new` must still accept: the
/// ones already accepted plus `old`, whose write may or may not have landed.
fn accepted_after(accepted: &[Value], old: &Value, new: &Value) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for value in accepted.iter().chain(std::iter::once(old)) {
        if value != new && !kept.contains(value) {
            kept.push(value.clone());
        }
    }
    kept
}

fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let invalid = |e: serde_json::Error| format!("{MANIFEST_FILE} is not a valid manifest: {e}");
    let raw: Value = serde_json::from_str(text).map_err(invalid)?;
    let version = raw.get("version").and_then(Value::as_u64);
    if version != Some(u64::from(VERSION)) {
        let found = version.map_or_else(|| "none".to_string(), |v| v.to_string());
        return Err(format!(
            "{MANIFEST_FILE} has version {found}, and this aetop reads version {VERSION}"
        ));
    }
    serde_json::from_value(raw).map_err(invalid)
}

/// The path of a manifest file: `~/`-prefixed below `home`, or a full path for
/// a tool whose folder is elsewhere. Neither may step upwards.
fn resolve(home: &Path, file: &str) -> Result<PathBuf, String> {
    let full = Path::new(file);
    if full.is_absolute() && full.components().all(|c| c != Component::ParentDir) {
        return Ok(full.to_path_buf());
    }
    let relative = file
        .strip_prefix(HOME_PREFIX)
        .map(Path::new)
        .filter(|p| {
            p.components().next().is_some()
                && p.components().all(|c| matches!(c, Component::Normal(_)))
        })
        .ok_or_else(|| format!("{file} is not a path below the home folder"))?;
    Ok(home.join(relative))
}

/// The file's text, empty when it does not exist yet.
fn read_text(path: &Path, file: &str) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("failed to read {file}: {e}")),
    }
}

fn open_document(format: Format, text: &str, file: &str) -> Result<Box<dyn Document>, String> {
    let opened: Result<Box<dyn Document>, String> = match format {
        Format::Json => JsonDoc::parse(text).map(|d| Box::new(d) as Box<dyn Document>),
        Format::Toml => TomlDoc::parse(text).map(|d| Box::new(d) as Box<dyn Document>),
    };
    opened.map_err(|e| untouched(file, &e))
}

fn untouched(file: &str, reason: &str) -> String {
    format!("{file} is {reason}; AE Agent Budget Dashboard left it untouched")
}

/// Writes through a temp file and a rename. The rename would replace a
/// read-only file whole, so one the user locked is refused first.
fn write_target(path: &Path, file: &str, text: &str) -> Result<(), String> {
    if fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        return Err(format!(
            "{file} is read-only; AE Agent Budget Dashboard did not change it"
        ));
    }
    let failed = |e: std::io::Error| format!("failed to write {file}: {e}");
    // A symlinked file keeps its link: the write replaces the file it points to.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    write_atomic_private(&path, text).map_err(failed)
}

/// Deletes the file when nothing is left in it, then its folder when that is
/// empty too. A file the user has since added to stays.
fn remove_if_blank(home: &Path, file: &str, format: Format) -> Result<(), String> {
    let path = resolve(home, file)?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("failed to read {file}: {e}")),
    };
    if !open_document(format, &text, file)?.is_blank() {
        return Err(format!(
            "left {file} in place: it holds changes made after setup"
        ));
    }
    fs::remove_file(&path).map_err(|e| format!("failed to delete {file}: {e}"))?;
    if let Some(dir) = path.parent() {
        // A folder that still holds anything is not ours to remove.
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

/// Puts one entry back. A key goes back to `prior` only while it still holds
/// `written` or an `accepted` value, so a value the user set since is never
/// overwritten. Returns a line to show when something stays as it is.
fn restore_entry(home: &Path, entry: &Entry) -> Result<Option<String>, String> {
    match &entry.change {
        Change::Value {
            file,
            format,
            key_path,
            prior,
            written,
            accepted,
        } => {
            let path = resolve(home, file)?;
            let text = read_text(&path, file)?;
            let mut doc = open_document(*format, &text, file)?;
            let current = doc.get(key_path)?;
            let want = prior.as_current();
            if current.as_ref() == want {
                return Ok(None);
            }
            let ours = current
                .as_ref()
                .is_some_and(|value| value == written || accepted.contains(value));
            if !ours {
                return Ok(Some(format!(
                    "left {} in {file} as it is: it changed after setup",
                    key_path.join(".")
                )));
            }
            match want {
                Some(value) => doc.set(key_path, value)?,
                None => doc.remove(key_path),
            }
            write_target(&path, file, &doc.render()).map(|()| None)
        }
        Change::ArrayElement {
            file,
            key_path,
            command,
            ..
        } => {
            let path = resolve(home, file)?;
            let text = read_text(&path, file)?;
            let mut doc = JsonDoc::parse(&text).map_err(|e| untouched(file, &e))?;
            if !doc.remove_command(key_path, command) {
                return Ok(None);
            }
            write_target(&path, file, &doc.render()).map(|()| None)
        }
    }
}

#[cfg(test)]
mod tests;
