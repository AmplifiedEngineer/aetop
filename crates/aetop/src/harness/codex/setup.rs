// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Codex: the `notify` program and the `[otel]`
//! exporter that sends Codex's logs to aetop's collector.

use serde_json::{json, Value};

use crate::collector::{self, State};
use crate::program;
use crate::run::Paths;
use crate::setup::manifest::{Change, Format, Owner, Target};
use crate::setup::{HarnessSetup, SetupContext};

const CONFIG_FILE: &str = "~/.codex/config.toml";
const NOTIFY_KEY: &str = "notify";
const HOOK_SUBCOMMAND: &str = "hook";
const TURN_EVENT: &str = "turn";
const OTEL_KEY: &str = "otel";
const REPLACE_QUESTION: &str = "Codex already runs another program when a turn ends, and it runs only one. Replace it with aetop? Uninstall puts it back.";
const SKIPPED_LINE: &str = "Codex already has a notify program, so aetop left it and does not see Codex turns. Run `aetop setup` without --yes to replace it.";
const REPLACE_OTEL_QUESTION: &str = "Codex already has telemetry settings in [otel]. Replace the exporter and prompt logging with aetop's? Uninstall puts them back.";
const SKIPPED_OTEL_LINE: &str = "Codex already has telemetry settings in [otel], so aetop left them and does not see Codex token counts. Run `aetop setup` without --yes to replace them.";

pub struct CodexSetup;

impl HarnessSetup for CodexSetup {
    fn setup(&self, ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
        let mut lines = set_up_notify(ctx)?;
        lines.extend(set_up_otel(ctx)?);
        Ok(lines)
    }
}

/// Codex's `notify` is the argv of one program, so another program's
/// cannot be chained: it is replaced only on a yes.
fn set_up_notify(ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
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

/// The `[otel]` keys that send Codex's logs to the collector. The trace
/// exporter is off because aetop reads no traces and Codex's are larger than
/// the collector accepts. The metrics exporter is left as the user has it.
fn wanted_otel(state: &State) -> Vec<(&'static str, Value)> {
    let exporter = json!({"otlp-http": {
        "endpoint": format!("http://127.0.0.1:{}/v1/logs", state.port),
        "protocol": "json",
        "headers": {"authorization": format!("Bearer {}", state.token)},
    }});
    vec![
        ("log_user_prompt", json!(false)),
        ("exporter", exporter),
        ("trace_exporter", json!("none")),
    ]
}

fn otel_target(key: &str) -> Target {
    Target::new(CONFIG_FILE, Format::Toml, &[OTEL_KEY, key])
}

/// Whether setup itself wrote `value` at `target`, so a later run can set it
/// again without asking.
fn written_by_aetop(ctx: &SetupContext<'_, '_>, target: &Target, value: &Value) -> bool {
    ctx.setup.manifest().entries.iter().any(|entry| {
        matches!(&entry.change, Change::Value { file, key_path, written, .. }
            if *file == target.file && *key_path == target.key_path && written == value)
    })
}

fn set_up_otel(ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
    let state = collector::ensure_state(&Paths::from_home(ctx.setup.home()))?;
    let wanted = wanted_otel(&state);
    let mut foreign = false;
    for (key, value) in &wanted {
        let target = otel_target(key);
        if let Some(current) = ctx.setup.current_value(&target)? {
            foreign |= current != *value && !written_by_aetop(ctx, &target, &current);
        }
    }
    if foreign {
        match ctx.consent.ask(REPLACE_OTEL_QUESTION, false) {
            Some(true) => {}
            Some(false) => return Ok(Vec::new()),
            None => return Ok(vec![SKIPPED_OTEL_LINE.to_string()]),
        }
    }
    for (key, value) in &wanted {
        ctx.setup
            .apply_value(&otel_target(key), value, Owner::Aetop)?;
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests;
