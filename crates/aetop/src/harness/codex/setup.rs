// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Codex.

use serde_json::json;

use crate::program;
use crate::setup::manifest::{Format, Owner, Target};
use crate::setup::{HarnessSetup, SetupContext};

const CONFIG_FILE: &str = "~/.codex/config.toml";
const NOTIFY_KEY: &str = "notify";
const HOOK_SUBCOMMAND: &str = "hook";
const TURN_EVENT: &str = "turn";
const REPLACE_QUESTION: &str = "Codex already runs another program when a turn ends, and it runs only one. Replace it with aetop? Uninstall puts it back.";
const SKIPPED_LINE: &str = "Codex already has a notify program, so aetop left it and does not see Codex turns. Run `aetop setup` without --yes to replace it.";

pub struct CodexSetup;

impl HarnessSetup for CodexSetup {
    /// Codex's `notify` is the argv of one program, so another program's
    /// cannot be chained: it is replaced only on a yes.
    fn setup(&self, ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
        let target = Target::new(CONFIG_FILE, Format::Toml, &[NOTIFY_KEY]);
        let ours = json!([program::NAME, HOOK_SUBCOMMAND, TURN_EVENT]);
        let current = ctx.setup.current_value(&target)?;
        if current.is_some_and(|existing| existing != ours) {
            match ctx.consent.ask(REPLACE_QUESTION, false) {
                Some(true) => {}
                Some(false) => return Ok(Vec::new()),
                None => return Ok(vec![SKIPPED_LINE.to_string()]),
            }
        }
        ctx.setup.apply_value(&target, &ours, Owner::Aetop)?;
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests;
