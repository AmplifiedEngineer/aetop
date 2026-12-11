// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Codex harness.

pub mod limits;
pub mod setup;
pub mod source;
pub mod telemetry;

use super::telemetry::TelemetryDecoder;
use super::{Harness, JoinKey};
use crate::limits::source::LimitsSource;
use crate::run::Paths;
use crate::setup::HarnessSetup;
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
}
