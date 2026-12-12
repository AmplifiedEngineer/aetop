// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Codex.

use crate::setup::{HarnessSetup, SetupContext};

pub struct CodexSetup;

impl HarnessSetup for CodexSetup {
    fn setup(&self, _ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}
