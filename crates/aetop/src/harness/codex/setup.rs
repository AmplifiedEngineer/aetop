// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Codex: the `notify` program and the `[otel]`
//! exporter that sends Codex's logs to aetop's collector.

use std::path::Path;

use serde_json::{json, Value};

use crate::collector::{self, State};
use crate::hook::CHAIN_FLAG;
use crate::program;
use crate::run::Paths;
use crate::setup::manifest::{Format, Owner, Setup, Target};
use crate::setup::{overwrote_line, HarnessSetup, SetupContext};

const NAME: &str = "Codex";
const CONFIG_FILE: &str = "~/.codex/config.toml";
const NOTIFY_KEY: &str = "notify";
const HOOK_SUBCOMMAND: &str = "hook";
const TURN_EVENT: &str = "turn";
const OTEL_KEY: &str = "otel";
const CHAIN_QUESTION: &str = "Codex already runs another program when a turn ends, and it runs only one. Keep that program and let AE Agent Budget Dashboard start it after each turn? Uninstall puts the setting back.";
const UNREADABLE_LINE: &str = "Codex's notify setting is not a list of words, so AE Agent Budget Dashboard left it and does not see Codex turns.";
const OWN_OTEL: &str = "telemetry settings in [otel]";

pub struct CodexSetup;

impl HarnessSetup for CodexSetup {
    fn setup(&self, ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
        let mut lines = set_up_notify(ctx)?;
        lines.extend(set_up_otel(ctx)?);
        Ok(lines)
    }

    fn file(&self, _home: &Path) -> String {
        CONFIG_FILE.to_string()
    }

    fn own_telemetry(&self, setup: &Setup) -> Result<Option<String>, String> {
        let path = collector::state_path(&Paths::from_home(setup.home()));
        let state = collector::read_state(&path).unwrap_or_default();
        own_telemetry(setup, &wanted_otel(&state))
    }
}

/// The `notify` value that runs aetop, then the program in `existing`. `None`
/// when `existing` is not an argv.
fn chained(ours: &[&str], existing: &Value) -> Option<Value> {
    let program = existing
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?;
    if program.is_empty() {
        return Some(json!(ours));
    }
    Some(json!([ours, &[CHAIN_FLAG], &program].concat()))
}

/// Whether `value` already runs aetop, alone or before another program.
fn runs_aetop(ours: &[&str], value: &Value) -> bool {
    value.as_array().is_some_and(|argv| {
        argv.len() >= ours.len() && ours.iter().zip(argv).all(|(word, arg)| arg == word)
    })
}

/// Codex's `notify` is the argv of one program, so another program's argv goes
/// after aetop's own and the hook starts it.
fn set_up_notify(ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
    let target = Target::new(CONFIG_FILE, Format::Toml, &[NOTIFY_KEY]);
    let ours = [program::NAME, HOOK_SUBCOMMAND, TURN_EVENT];
    let wanted = match ctx.setup.current_value(&target)? {
        None => json!(ours),
        Some(existing) if runs_aetop(&ours, &existing) => existing,
        Some(existing) => {
            let Some(wanted) = chained(&ours, &existing) else {
                return Ok(vec![UNREADABLE_LINE.to_string()]);
            };
            if ctx.consent.ask(CHAIN_QUESTION, true) == Some(false) {
                return Ok(Vec::new());
            }
            wanted
        }
    };
    ctx.setup.apply_value(&target, &wanted, Owner::Aetop)?;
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

/// Whether `[otel]` holds a value for one of aetop's keys that aetop did not write.
fn own_telemetry(setup: &Setup, wanted: &[(&str, Value)]) -> Result<Option<String>, String> {
    for (key, value) in wanted {
        let target = otel_target(key);
        let current = setup.current_value(&target)?;
        if current.is_some_and(|current| current != *value && !setup.wrote(&target, &current)) {
            return Ok(Some(OWN_OTEL.to_string()));
        }
    }
    Ok(None)
}

fn set_up_otel(ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
    let state = collector::ensure_state(&Paths::from_home(ctx.setup.home()))?;
    let wanted = wanted_otel(&state);
    let own = own_telemetry(ctx.setup, &wanted)?;
    if let Some(own) = &own {
        if !ctx.overwrites(NAME, own) {
            return Ok(vec![format!(
                "left {NAME}'s {own}: AE Agent Budget Dashboard does not see {NAME} token counts"
            )]);
        }
    }
    for (key, value) in &wanted {
        ctx.setup
            .apply_value(&otel_target(key), value, Owner::Aetop)?;
    }
    Ok(own
        .map(|own| overwrote_line(NAME, &own))
        .into_iter()
        .collect())
}

#[cfg(test)]
mod tests;
