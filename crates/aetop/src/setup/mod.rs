// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes in a harness's own files, and the manifest that
//! lets `aetop uninstall` put each change back.

mod json_edit;
pub mod manifest;
mod toml_edit;

use serde_json::Value;

/// One harness settings file, held in memory so an edit never half-writes it.
/// Values cross this boundary as JSON whatever the file format is.
pub(crate) trait Document {
    /// The value at `path`, `None` when no key sits there.
    fn get(&self, path: &[String]) -> Result<Option<Value>, String>;
    /// Sets the key at `path`, creating the tables above it.
    fn set(&mut self, path: &[String], value: &Value) -> Result<(), String>;
    /// Removes the key at `path` and any table that this leaves empty.
    fn remove(&mut self, path: &[String]);
    /// The file text, in the layout the harness writes.
    fn render(&self) -> String;
}
