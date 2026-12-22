// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Claude Code harness.

pub mod limits;
pub mod setup;
pub mod source;
pub mod telemetry;
pub mod telemetry_env;

use super::telemetry::TelemetryDecoder;
use super::{Harness, JoinKey};
use crate::account::account_label;
use crate::ingest::{ingest_claude, IngestStats};
use crate::limits::source::LimitsSource;
use crate::read_progress::ReadProgress;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::util::command::ProcessRunner;
use crate::util::store::Connection;
use crate::UsageSource;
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
        if let Some(dir) = paths.db.parent() {
            crate::session_account::import(conn, dir)?;
            crate::session_account::repair_joined_keys(conn)?;
        }
        let account = account_label(&paths.claude_json);
        ingest_claude(&*source, &account, conn, progress.of(ID), on_batch)
    }
}
