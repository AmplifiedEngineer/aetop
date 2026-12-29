// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes in a harness's own files, and the manifest that
//! lets `aetop uninstall` put each change back.

pub mod cmd;
pub mod consent;
mod json_edit;
pub mod manifest;
mod toml_edit;
pub mod wizard;

#[cfg(test)]
pub(crate) mod testing;

use std::path::Path;

use serde_json::Value;

use consent::Consent;
use manifest::Setup;

/// A harness reads its telemetry settings once, when a session starts.
pub(crate) const RESTART_HINT: &str = "restart each Claude Code or Codex session opened before `aetop setup`: it sends telemetry only after a restart";

/// Everything one harness's setup touches, handed in so a test can point it
/// at a scratch home with scripted answers.
pub struct SetupContext<'a, 'p> {
    pub setup: &'a mut Setup,
    pub consent: &'a mut Consent<'p>,
    /// Whether to overwrite telemetry aetop did not set. `None` asks, or takes
    /// the default yes.
    pub overwrite_telemetry: Option<bool>,
}

impl SetupContext<'_, '_> {
    /// Whether `harness` loses `own`, the telemetry it has now, to aetop.
    pub(crate) fn overwrites(&mut self, harness: &str, own: &str) -> bool {
        self.overwrite_telemetry
            .or_else(|| self.consent.ask(&overwrite_question(harness, own), true))
            .unwrap_or(true)
    }
}

/// The question both the wizard and the plain prompts ask.
pub(crate) fn overwrite_question(harness: &str, own: &str) -> String {
    format!(
        "{harness} already has {own}. Overwrite it to send telemetry to AE Agent Budget Dashboard? `aetop uninstall` puts it back."
    )
}

pub(crate) fn overwrote_line(harness: &str, own: &str) -> String {
    format!(
        "{harness} sends its telemetry to AE Agent Budget Dashboard now: setup overwrote its {own}"
    )
}

/// What `aetop setup` does for one harness.
pub trait HarnessSetup {
    /// Applies the harness's changes through `ctx.setup`. The lines returned
    /// are for the user. An error is the one line that says why this
    /// harness was left as it was.
    fn setup(&self, ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String>;

    /// The settings file setup edits, below `~` when it is under the home folder.
    fn file(&self, home: &Path) -> String;

    /// The telemetry the harness has that aetop did not set, in words that
    /// never hold a header value. Changes nothing.
    fn own_telemetry(&self, setup: &Setup) -> Result<Option<String>, String>;
}

/// One harness settings file, held in memory so an edit never half-writes it.
/// Values cross this boundary as JSON whatever the file format is.
pub(crate) trait Document {
    /// The value at `path`, `None` when no key sits there.
    fn get(&self, path: &[String]) -> Result<Option<Value>, String>;
    /// Sets the key at `path`, creating the tables above it.
    fn set(&mut self, path: &[String], value: &Value) -> Result<(), String>;
    /// Removes the key at `path` and any table that this leaves empty.
    fn remove(&mut self, path: &[String]);
    /// Whether nothing is left in the file.
    fn is_blank(&self) -> bool;
    /// The file text, in the layout the harness writes.
    fn render(&self) -> String;
}
