// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Claude Code harness.

pub mod source;

use super::{Harness, JoinKey};
use crate::run::Paths;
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
}
