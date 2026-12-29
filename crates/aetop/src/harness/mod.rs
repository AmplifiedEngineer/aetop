// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The coding agents aetop reads, one `Harness` each. The registry is the one
//! list of them, so a new agent is a new entry here and nothing else.

pub mod claude_code;
pub mod codex;
pub mod telemetry;

use crate::conversation::{Entry, Mark, ToolCall};
use crate::ingest::IngestStats;
use crate::limits::source::LimitsSource;
use crate::read_progress::ReadProgress;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::util::store::Connection;
use crate::UsageSource;
use std::path::PathBuf;
use telemetry::TelemetryDecoder;

/// How a harness's telemetry rows find the transcript events they price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinKey {
    /// Telemetry repeats the transcript's session and request ids, so one
    /// request is one exact match.
    SessionRequest,
    /// No id is shared, so only a whole session can be compared.
    None,
}

pub trait Harness {
    /// The agent name stored on every event and used as its source name.
    fn id(&self) -> &str;
    /// The agent's session history under `paths`.
    fn transcripts(&self, paths: &Paths) -> Box<dyn UsageSource>;
    fn join_key(&self) -> JoinKey;
    /// What `aetop setup` changes in this agent's own files.
    fn setup(&self) -> Box<dyn HarnessSetup>;
    /// Where this agent's plan limits are read from, in the order to try.
    fn limits(&self, paths: &Paths) -> Vec<Box<dyn LimitsSource>>;
    /// Reads the OTLP bodies this agent posts to the collector.
    fn telemetry(&self) -> Box<dyn TelemetryDecoder>;
    /// Reads this agent's new history into the store. `on_batch(done, total)`
    /// reports the first-run backfill after each committed batch.
    fn ingest(
        &self,
        paths: &Paths,
        conn: &Connection,
        progress: &mut ReadProgress,
        on_batch: &mut dyn FnMut(usize, usize) -> bool,
    ) -> Result<IngestStats, String>;
    /// The name shown beside a reply, such as `Claude`.
    fn speaker(&self) -> &'static str;
    /// Every transcript with the id of its session.
    fn conversation_files(&self, paths: &Paths) -> Vec<(String, PathBuf)>;
    /// What one transcript line says, each entry with a key that is the same
    /// whenever the line is read again.
    fn said(&self, line: &str) -> Vec<(String, Entry)>;
    /// What one transcript line marks beside what was said, keyed like `said`.
    fn marks(&self, line: &str) -> Vec<(String, Mark)>;
    /// The tool calls one transcript line makes or reports as failed. Empty for
    /// a harness whose transcript does not say which calls failed.
    fn tool_calls(&self, line: &str) -> Vec<ToolCall>;
    /// Whether `marks` names the tool calls that failed.
    fn marks_failures(&self) -> bool;
}

/// Every harness, in the order they are ingested.
pub fn registry() -> Vec<Box<dyn Harness>> {
    vec![Box::new(claude_code::ClaudeCode), Box::new(codex::Codex)]
}
