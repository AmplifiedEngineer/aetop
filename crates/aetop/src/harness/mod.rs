// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The coding agents aetop reads, one `Harness` each. The registry is the one
//! list of them, so a new agent is a new entry here and nothing else.

pub mod claude_code;
pub mod codex;
pub mod telemetry;

use crate::conversation::Conversation;
use crate::ingest::IngestStats;
use crate::limits::source::LimitsSource;
use crate::read_progress::ReadProgress;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::util::store::Connection;
use crate::UsageSource;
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
    /// What was said in session `id`, `None` when this agent has no transcript
    /// of it.
    fn conversation(&self, paths: &Paths, id: &str) -> Option<Conversation>;
}

/// Every harness, in the order they are ingested.
pub fn registry() -> Vec<Box<dyn Harness>> {
    vec![Box::new(claude_code::ClaudeCode), Box::new(codex::Codex)]
}
