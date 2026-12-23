// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Claude Code: the telemetry `env` keys and
//! the five hooks in `settings.json` of Claude Code's folder, the question before it
//! takes over the user's own telemetry endpoint, and the one question about
//! fetching limits with the login token.

use serde_json::{json, Map, Value};
use std::path::Path;

use super::telemetry_env;
use crate::collector;
use crate::config;
use crate::program;
use crate::run::{claude_dir, Paths};
use crate::setup::manifest::{Change, Format, Owner, Setup, Target};
use crate::setup::{HarnessSetup, SetupContext};

const SETTINGS_NAME: &str = "settings.json";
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
        let file = settings_file(ctx.setup.home());
        let env = object_of(
            ctx.setup
                .current_value(&settings_target(&file, &[ENV_KEY]))?,
        );
        let paths = Paths::from_home(ctx.setup.home());
        let state = collector::ensure_state(&paths)?;
        let mut lines = Vec::new();
        match kept_own_telemetry(ctx, &file, &env, &state) {
            Some(kept) => lines.push(format!(
                "left Claude Code's {kept}: aetop shows Claude Code usage from its transcripts only"
            )),
            None => apply_telemetry_env(ctx, &file, &env, &state)?,
        }
        for (event, argument) in HOOKS {
            let command = format!("{} hook {argument}", program::NAME);
            ctx.setup.apply_array_element(
                &settings_target(&file, &[HOOKS_KEY, event]),
                &command,
                &hook_group(&command),
                Owner::Aetop,
            )?;
        }
        ask_token_fetch(ctx)?;
        Ok(lines)
    }
}

/// The settings file as the manifest names it: below `~` when it is under the
/// home folder, else its full path.
fn settings_file(home: &Path) -> String {
    let path = claude_dir(home).join(SETTINGS_NAME);
    match path.strip_prefix(home) {
        Ok(below) => format!("~/{}", below.display()),
        Err(_) => path.display().to_string(),
    }
}

fn apply_telemetry_env(
    ctx: &mut SetupContext<'_, '_>,
    file: &str,
    env: &Map<String, Value>,
    state: &collector::State,
) -> Result<(), String> {
    let overrides = telemetry_env::overrides(state)
        .into_iter()
        .filter(|(key, _)| env.contains_key(*key));
    for (key, value) in telemetry_env::wanted(state).into_iter().chain(overrides) {
        ctx.setup.apply_value(
            &settings_target(file, &[ENV_KEY, key]),
            &json!(value),
            Owner::Aetop,
        )?;
    }
    Ok(())
}

/// What the user set up for a collector of their own, when they keep it.
/// `--yes` keeps it: taking over someone's telemetry needs a typed yes. The
/// text never holds a header value, which can be a login.
fn kept_own_telemetry(
    ctx: &mut SetupContext<'_, '_>,
    file: &str,
    env: &Map<String, Value>,
    state: &collector::State,
) -> Option<String> {
    let ours: Vec<(&str, String)> = telemetry_env::wanted(state)
        .into_iter()
        .chain(telemetry_env::overrides(state))
        .collect();
    let theirs = |key: &&str| {
        env.get(*key).is_some_and(|current| {
            !ours
                .iter()
                .any(|(k, v)| k == key && current.as_str() == Some(v))
                && !aetop_manages(ctx.setup, file, key)
        })
    };
    let endpoint = telemetry_env::ENDPOINT_KEYS
        .iter()
        .find(|key| theirs(key))
        .and_then(|key| env.get(*key)?.as_str());
    let (question, kept) = match endpoint {
        Some(current) => (
            format!(
                "Claude Code sends its telemetry to {current}. Send it to aetop instead? aetop uninstall puts {current} back."
            ),
            format!("telemetry going to {current}"),
        ),
        None => {
            let key = telemetry_env::HEADER_KEYS.iter().find(|key| theirs(key))?;
            (
                format!(
                    "Claude Code has its own telemetry headers in {key}. Send telemetry to aetop instead? aetop uninstall puts them back."
                ),
                format!("{key} as it is"),
            )
        }
    };
    let replace = ctx.consent.ask(&question, false).unwrap_or(false);
    (!replace).then_some(kept)
}

/// Whether an earlier setup took `key` over. A re-run then sets a hand-changed
/// value back without asking, as it does for every key.
fn aetop_manages(setup: &Setup, file: &str, key: &str) -> bool {
    let path = [ENV_KEY, key];
    setup
        .manifest()
        .entries
        .iter()
        .any(|entry| match &entry.change {
            Change::Value {
                file: changed,
                key_path,
                ..
            } => changed == file && key_path.iter().map(String::as_str).eq(path),
            _ => false,
        })
}

fn settings_target(file: &str, key_path: &[&str]) -> Target {
    Target::new(file, Format::Json, key_path)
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
