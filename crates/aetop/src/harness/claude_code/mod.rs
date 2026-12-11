// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Claude Code harness.

pub mod setup;
pub mod source;
pub mod telemetry_env;

use super::{Harness, JoinKey};
use crate::limits::source::LimitsSource;
use crate::run::Paths;
use crate::setup::HarnessSetup;
use crate::UsageSource;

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

    fn limits(&self, _paths: &Paths) -> Vec<Box<dyn LimitsSource>> {
        Vec::new()
    }
}
