// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The coding agents aetop reads, one `Harness` each. The registry is the one
//! list of them, so a new agent is a new entry here and nothing else.

pub mod claude_code;
pub mod codex;

use crate::run::Paths;
use crate::UsageSource;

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
}

/// Every harness, in the order they are ingested.
pub fn registry() -> Vec<Box<dyn Harness>> {
    vec![Box::new(claude_code::ClaudeCode), Box::new(codex::Codex)]
}
