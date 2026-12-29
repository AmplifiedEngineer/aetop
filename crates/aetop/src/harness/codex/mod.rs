// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Codex harness.

mod conversation;
pub mod limits;
pub mod setup;
pub mod source;
pub mod telemetry;

use super::telemetry::TelemetryDecoder;
use super::{Harness, JoinKey};
use crate::account::UNKNOWN_ACCOUNT;
use crate::conversation::{Entry, Mark, ToolCall};
use crate::ingest::{ingest_new, IngestStats};
use crate::limits::poller::store_first_fresh;
use crate::limits::source::LimitsSource;
use crate::read_progress::ReadProgress;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::util::store::Connection;
use crate::UsageSource;
use std::path::PathBuf;

pub const ID: &str = "codex";

pub struct Codex;

impl Harness for Codex {
    fn id(&self) -> &str {
        ID
    }

    fn transcripts(&self, paths: &Paths) -> Box<dyn UsageSource> {
        Box::new(source::CodexSource::new(paths.codex_sessions.clone()))
    }

    fn join_key(&self) -> JoinKey {
        JoinKey::None
    }

    fn setup(&self) -> Box<dyn HarnessSetup> {
        Box::new(setup::CodexSetup)
    }

    fn limits(&self, paths: &Paths) -> Vec<Box<dyn LimitsSource>> {
        vec![Box::new(limits::RolloutLimits::new(
            paths.codex_sessions.clone(),
        ))]
    }

    fn speaker(&self) -> &'static str {
        "Codex"
    }

    fn conversation_files(&self, paths: &Paths) -> Vec<(String, PathBuf)> {
        conversation::files(&paths.codex_sessions)
    }

    fn said(&self, line: &str) -> Vec<(String, Entry)> {
        conversation::said(line)
    }

    fn marks(&self, line: &str) -> Vec<(String, Mark)> {
        conversation::marks(line)
    }

    fn tool_calls(&self, _line: &str) -> Vec<ToolCall> {
        Vec::new()
    }

    fn marks_failures(&self) -> bool {
        false
    }

    fn telemetry(&self) -> Box<dyn TelemetryDecoder> {
        Box::new(telemetry::CodexDecoder)
    }

    fn ingest(
        &self,
        paths: &Paths,
        conn: &Connection,
        progress: &mut ReadProgress,
        _on_batch: &mut dyn FnMut(usize, usize) -> bool,
    ) -> Result<IngestStats, String> {
        if !paths.codex_sessions.is_dir() {
            return Ok(IngestStats::default());
        }
        let source = self.transcripts(paths);
        let progress = progress.of(ID);
        let ingested = ingest_new(&*source, UNKNOWN_ACCOUNT, conn, progress)?;
        // The rollouts carry the plan windows too, so they are read
        // with the transcripts instead of on a timer.
        if progress.read_any() {
            store_first_fresh(
                conn,
                &self.limits(paths),
                &crate::util::time::SharedClock::Wall,
            );
        }
        Ok(ingested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::scratch_paths;

    #[test]
    fn ingest_skips_and_stores_nothing_when_the_sessions_folder_is_missing() {
        // Arrange
        let paths = scratch_paths("codex-ingest-missing-sessions");
        let conn = Connection::open_in_memory().unwrap();
        crate::limits::store::SCHEMA_SQL
            .split(';')
            .filter(|s| !s.trim().is_empty())
            .for_each(|s| conn.execute_batch(&format!("{s};")).unwrap());

        // Act
        let stats = Codex
            .ingest(&paths, &conn, &mut ReadProgress::default(), &mut |_, _| {
                true
            })
            .unwrap();

        // Assert
        assert_eq!(stats, IngestStats::default());
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM limits", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}
