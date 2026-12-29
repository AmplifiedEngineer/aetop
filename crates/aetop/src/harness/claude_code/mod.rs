// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Claude Code harness.

mod conversation;
pub mod limits;
pub mod setup;
pub mod source;
pub mod telemetry;
pub mod telemetry_env;

use super::telemetry::TelemetryDecoder;
use super::{Harness, JoinKey};
use crate::account::account_label;
use crate::conversation::{Entry, Mark, ToolCall};
use crate::ingest::{ingest_claude, IngestStats};
use crate::limits::source::LimitsSource;
use crate::read_progress::ReadProgress;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::util::command::ProcessRunner;
use crate::util::store::Connection;
use crate::UsageSource;
use std::path::PathBuf;
use std::sync::Arc;

pub const ID: &str = "claude-code";

pub struct ClaudeCode;

impl Harness for ClaudeCode {
    fn id(&self) -> &str {
        ID
    }

    fn transcripts(&self, paths: &Paths) -> Box<dyn UsageSource> {
        Box::new(source::ClaudeCodeSource::new(paths.claude_projects.clone()))
    }

    fn join_key(&self) -> JoinKey {
        JoinKey::SessionRequest
    }

    fn setup(&self) -> Box<dyn HarnessSetup> {
        Box::new(setup::ClaudeCodeSetup)
    }

    fn limits(&self, paths: &Paths) -> Vec<Box<dyn LimitsSource>> {
        limits::sources(paths, Arc::new(ProcessRunner))
    }

    fn telemetry(&self) -> Box<dyn TelemetryDecoder> {
        Box::new(telemetry::ClaudeCodeDecoder)
    }

    fn ingest(
        &self,
        paths: &Paths,
        conn: &Connection,
        progress: &mut ReadProgress,
        on_batch: &mut dyn FnMut(usize, usize) -> bool,
    ) -> Result<IngestStats, String> {
        let source = self.transcripts(paths);
        crate::backfill::run_once(&*source, conn)?;
        crate::backfill::run_request_ids_once(&*source, conn)?;
        let account = account_label(&paths.claude_json);
        ingest_claude(&*source, &account, conn, progress.of(ID), on_batch)
    }

    fn speaker(&self) -> &'static str {
        "Claude"
    }

    fn conversation_files(&self, paths: &Paths) -> Vec<(String, PathBuf)> {
        conversation::files(&paths.claude_projects)
    }

    fn said(&self, line: &str) -> Vec<(String, Entry)> {
        conversation::said(line)
    }

    fn marks(&self, line: &str) -> Vec<(String, Mark)> {
        conversation::marks(line)
    }

    fn tool_calls(&self, line: &str) -> Vec<ToolCall> {
        conversation::tool_calls(line)
    }

    fn marks_failures(&self) -> bool {
        true
    }
}
