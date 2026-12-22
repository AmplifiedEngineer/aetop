// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Claude Code: the telemetry `env` keys and
//! the three hooks in `~/.claude/settings.json`, the question before it
//! takes over the user's own telemetry endpoint, and the one question about
//! fetching limits with the login token.

use serde_json::{json, Map, Value};

use super::telemetry_env;
use crate::collector;
use crate::config;
use crate::program;
use crate::run::Paths;
use crate::setup::manifest::{Change, Format, Owner, Setup, Target};
use crate::setup::{HarnessSetup, SetupContext};

const SETTINGS_FILE: &str = "~/.claude/settings.json";
const ENV_KEY: &str = "env";
const HOOKS_KEY: &str = "hooks";
const TOKEN_QUESTION: &str = "Fetch your Claude Code limits with your login token? aetop reads it from the Keychain at each call, never stores it, and sends it only to Anthropic.";

/// A Claude Code hook event and the `aetop hook` argument it runs.
const HOOKS: [(&str, &str); 5] = [
    ("SessionStart", "start"),
    ("UserPromptSubmit", "prompt"),
    ("Stop", "stop"),
    ("Notification", "waiting"),
    ("SessionEnd", "end"),
];

pub struct ClaudeCodeSetup;

impl HarnessSetup for ClaudeCodeSetup {
    fn setup(&self, ctx: &mut SetupContext<'_, '_>) -> Result<Vec<String>, String> {
        // Reading first stops a settings file that does not parse before
        // anything is asked or written.
        let env = object_of(ctx.setup.current_value(&settings_target(&[ENV_KEY]))?);
        let paths = Paths::from_home(ctx.setup.home());
        let state = collector::ensure_state(&paths)?;
        let mut lines = Vec::new();
        match kept_own_endpoint(ctx, &env, state.port) {
            Some(endpoint) => lines.push(format!(
                "left Claude Code's telemetry going to {endpoint}: aetop shows Claude Code usage from its transcripts only"
            )),
            None => apply_telemetry_env(ctx, &state)?,
        }
        for (event, argument) in HOOKS {
            let command = format!("{} hook {argument}", program::NAME);
            ctx.setup.apply_array_element(
                &settings_target(&[HOOKS_KEY, event]),
                &command,
                &hook_group(&command),
                Owner::Aetop,
            )?;
        }
        ask_token_fetch(ctx)?;
        Ok(lines)
    }
}

fn apply_telemetry_env(
    ctx: &mut SetupContext<'_, '_>,
    state: &collector::State,
) -> Result<(), String> {
    for (key, value) in telemetry_env::wanted(state) {
        ctx.setup.apply_value(
            &settings_target(&[ENV_KEY, key]),
            &json!(value),
            Owner::Aetop,
        )?;
    }
    Ok(())
}

/// The endpoint of a collector the user set up themselves, when they keep it.
/// `--yes` keeps it: taking over someone's telemetry needs a typed yes.
fn kept_own_endpoint(
    ctx: &mut SetupContext<'_, '_>,
    env: &Map<String, Value>,
    aetop_port: u16,
) -> Option<String> {
    let current = env.get(telemetry_env::ENDPOINT_KEY)?.as_str()?;
    let theirs = current != telemetry_env::loopback_endpoint(aetop_port)
        && !aetop_manages_endpoint(ctx.setup);
    if !theirs {
        return None;
    }
    let question = format!(
        "Claude Code sends its telemetry to {current}. Send it to aetop instead? aetop uninstall puts {current} back."
    );
    let replace = ctx.consent.ask(&question, false).unwrap_or(false);
    (!replace).then(|| current.to_string())
}

/// Whether an earlier setup took the endpoint over. A re-run then sets a
/// hand-changed endpoint back without asking, as it does for every key.
fn aetop_manages_endpoint(setup: &Setup) -> bool {
    let endpoint_path = [ENV_KEY, telemetry_env::ENDPOINT_KEY];
    setup
        .manifest()
        .entries
        .iter()
        .any(|entry| match &entry.change {
            Change::Value { file, key_path, .. } => {
                file == SETTINGS_FILE && key_path.iter().map(String::as_str).eq(endpoint_path)
            }
            _ => false,
        })
}

fn settings_target(key_path: &[&str]) -> Target {
    Target::new(SETTINGS_FILE, Format::Json, key_path)
}

fn object_of(value: Option<Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn hook_group(command: &str) -> Value {
    json!({"matcher": "", "hooks": [{"type": "command", "command": command}]})
}

/// Asks whether limits may be fetched with the login token, unless an answer
/// is already stored. Only a typed yes turns it on: `--yes` skips the question
/// and leaves it unanswered, so a later setup still asks.
fn ask_token_fetch(ctx: &mut SetupContext<'_, '_>) -> Result<(), String> {
    let home = ctx.setup.home().to_path_buf();
    if config::stored_strict(&home, config::TOKEN_FETCH_KEY)?.is_some() {
        return Ok(());
    }
    let Some(answer) = ctx.consent.ask(TOKEN_QUESTION, false) else {
        return Ok(());
    };
    config::write_key(&home, config::TOKEN_FETCH_KEY, &json!(answer))
}

#[cfg(test)]
mod tests;
