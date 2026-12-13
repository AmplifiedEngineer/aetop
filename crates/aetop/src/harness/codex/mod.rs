// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Codex harness.

pub mod limits;
pub mod setup;
pub mod source;
pub mod telemetry;

use super::telemetry::TelemetryDecoder;
use super::{Harness, JoinKey};
use crate::account::UNKNOWN_ACCOUNT;
use crate::ingest::{ingest, IngestStats};
use crate::limits::poller::store_first_fresh;
use crate::limits::source::LimitsSource;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::util::store::Connection;
use crate::util::time::SystemClock;
use crate::UsageSource;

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

    fn telemetry(&self) -> Box<dyn TelemetryDecoder> {
        Box::new(telemetry::CodexDecoder)
    }

    fn ingest(
        &self,
        paths: &Paths,
        conn: &Connection,
        _on_batch: &mut dyn FnMut(usize, usize) -> bool,
    ) -> Result<IngestStats, String> {
        if !paths.codex_sessions.is_dir() {
            return Ok(IngestStats::default());
        }
        let source = self.transcripts(paths);
        let ingested = ingest(&*source, UNKNOWN_ACCOUNT, conn)?;
        // The rollouts carry the plan windows too, so they are read
        // with the transcripts instead of on a timer.
        store_first_fresh(conn, &self.limits(paths), &SystemClock);
        Ok(ingested)
    }
}
