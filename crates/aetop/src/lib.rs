// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Usage tracking: a `UsageSource` adapter turns one coding agent's local
//! session history into normalized events. Aggregation and storage never see
//! an agent's own file format, so a second source only implements the trait.

pub mod account;
pub mod account_cmd;
pub mod account_move;
pub mod account_sessions;
pub mod account_store;
pub mod agent_names;
pub mod aggregate;
pub mod api;
pub mod auto_sync;
pub mod backfill;
pub mod burnup;
pub mod cli;
pub mod collector;
pub mod command;
pub mod config;
pub mod config_cmd;
pub mod conversation;
pub mod cost_merge;
pub mod daemon;
pub mod data;
pub mod db;
pub mod entry;
pub mod harness;
pub mod heartbeat;
pub mod history;
pub mod hook;
pub mod http;
pub mod ingest;
pub mod insights;
pub mod limits;
pub mod limits_source;
pub mod machine;
pub mod machine_rows;
pub mod otlp;
pub mod overview;
pub mod period;
pub mod plan;
pub mod price_refresh;
pub mod price_table;
pub mod pricing;
pub mod program;
pub mod query;
pub mod read_progress;
pub mod receiver;
pub mod repo;
pub mod run;
pub mod say;
pub mod service;
pub mod session_account;
pub mod session_state;
pub mod session_view;
pub mod sessions;
pub mod setup;
pub mod spend;
pub mod summary;
pub mod sync_cmd;
pub mod sync_tables;
pub mod telemetry_db;
pub mod telemetry_detect;
pub mod telemetry_status;
pub mod tui;
pub mod tz;
pub mod util;
pub mod writer;

/// Where an event's cost came from. Only a telemetry cost is exact: the other
/// two are estimates and views mark them as such.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CostSource {
    /// Priced from the price table.
    #[default]
    Table,
    /// Reported by Claude Code through telemetry.
    Telemetry,
    /// Priced from a per token rate learned from the telemetry of the same
    /// model, because the price table lacks it.
    Learned,
}

impl CostSource {
    pub fn is_estimate(self) -> bool {
        self != CostSource::Telemetry
    }
}

/// One assistant message's token usage and derived cost. `event_id` is the
/// source's own unique message id, the dedup key (a message can span several
/// transcript lines carrying identical usage). `cache_creation_1h_tokens` is
/// the part of `cache_creation_tokens` written to the one hour cache; the rest
/// is the five minute cache. `agent` names the source (empty is filled with
/// the source name at ingest). `cost_usd` and `unpriced` are derived from the
/// token counts by `apply_pricing`, never read back from storage.
/// `request_id` is the API request the message answered (Claude Code only,
/// empty when the source has none), the key that joins telemetry cost onto it.
/// `cost_source` says where `cost_usd` came from. `machine` is
/// the id of the computer that wrote the row, filled when the event is read
/// from the store and ignored when one is written (the store stamps its own).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageEvent {
    pub event_id: String,
    pub timestamp: i64,
    pub session_id: String,
    pub account: String,
    pub agent: String,
    pub model: String,
    pub effort: String,
    pub repo: String,
    pub branch: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cache_creation_1h_tokens: u64,
    pub cache_read_tokens: u64,
    pub cost_usd: f64,
    pub unpriced: bool,
    pub request_id: String,
    pub cost_source: CostSource,
    pub machine: String,
}

impl UsageEvent {
    /// The token counts in the shape the price table takes.
    pub fn tokens(&self) -> pricing::Tokens {
        let one_hour = self
            .cache_creation_1h_tokens
            .min(self.cache_creation_tokens);
        pricing::Tokens {
            input: self.input_tokens,
            output: self.output_tokens,
            cache_write_5m: self.cache_creation_tokens - one_hour,
            cache_write_1h: one_hour,
            cache_read: self.cache_read_tokens,
        }
    }

    /// Prices the event from its own token counts. A model missing from the
    /// price table costs 0 and is flagged `unpriced` (when it used tokens).
    pub fn apply_pricing(&mut self) {
        let tokens = self.tokens();
        match pricing::cost_usd(&self.model, &tokens) {
            Some(usd) => {
                self.cost_usd = usd;
                self.unpriced = false;
                self.cost_source = CostSource::Table;
            }
            None => {
                self.cost_source = CostSource::Table;
                self.cost_usd = 0.0;
                self.unpriced = tokens.total() > 0;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Skill,
    Agent,
}

impl ToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolKind::Skill => "skill",
            ToolKind::Agent => "agent",
        }
    }
}

/// One `Skill` or `Agent` tool call. `event_id` is the tool_use id.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInvocationEvent {
    pub event_id: String,
    pub timestamp: i64,
    pub session_id: String,
    pub account: String,
    pub kind: ToolKind,
    pub name: String,
}

/// Everything a source yields for one scan.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Events {
    pub usage: Vec<UsageEvent>,
    pub tools: Vec<ToolInvocationEvent>,
}

/// An agent's local history, read as normalized events. Events carry an empty
/// `account`; ingest tags it once per run.
pub trait UsageSource {
    /// Stable name keying this source's watermark.
    fn name(&self) -> &str;
    /// Events with `timestamp >= watermark` (epoch seconds). The boundary is
    /// inclusive: a re-read of the boundary second is absorbed by dedup.
    fn events_since(&self, watermark: i64) -> Result<Events, String>;
    /// The events added since the pass that left `progress`, which this call
    /// moves on. A source that keeps no progress gives all of `events_since`.
    fn new_events(
        &self,
        watermark: i64,
        _progress: &mut read_progress::SourceProgress,
    ) -> Result<Events, String> {
        self.events_since(watermark)
    }
    /// This source as a `FileBatches`, when it can read its history a few files
    /// at a time. The first read of a large history uses it to commit as it goes.
    fn file_batches(&self) -> Option<&dyn FileBatches> {
        None
    }
}

/// A source whose history is a list of files, readable in any slice of it.
pub trait FileBatches {
    /// Every file of the history, in a stable order.
    fn batch_files(&self) -> Vec<std::path::PathBuf>;
    /// The events of `files`, with no lower time bound.
    fn read_batch(&self, files: &[std::path::PathBuf]) -> Events;
}
