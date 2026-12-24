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

use serde_json::Value;

use consent::Consent;
use manifest::Setup;

/// Everything one harness's setup touches, handed in so a test can point it
/// at a scratch home with scripted answers.
pub struct SetupContext<'a, 'p> {
    pub setup: &'a mut Setup,
    pub consent: &'a mut Consent<'p>,
}

/// What `aetop setup` does for one harness.
pub trait HarnessSetup {
    /// Applies the harness's changes through `ctx.setup`. The lines returned
    /// are for the user. An error is the one line that says why this
    /// harness was left as it was.
    fn setup(&self, ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String>;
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
