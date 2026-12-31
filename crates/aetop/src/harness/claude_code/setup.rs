// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What `aetop setup` changes for Claude Code: the telemetry `env` keys and
//! the five hooks in `settings.json` of Claude Code's folder, the question before it
//! takes over the user's own telemetry endpoint.

use serde_json::{json, Map, Value};
use std::path::Path;

use super::telemetry_env;
use crate::collector;
use crate::program;
use crate::run::{claude_dir, Paths};
use crate::setup::manifest::{Format, Owner, Setup, Target};
use crate::setup::{overwrote_line, HarnessSetup, SetupContext};

const NAME: &str = "Claude Code";
const SETTINGS_NAME: &str = "settings.json";
const ENV_KEY: &str = "env";
const HOOKS_KEY: &str = "hooks";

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
        let own = own_telemetry(ctx.setup, &file, &env, &state);
        match own {
            Some(own) if !ctx.overwrites(NAME, &own) => lines.push(format!(
                "left {NAME}'s {own}: AE Agent Budget Dashboard shows {NAME} usage from its transcripts only"
            )),
            own => {
                apply_telemetry_env(ctx, &file, &env, &state)?;
                lines.extend(own.map(|own| overwrote_line(NAME, &own)));
            }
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
        Ok(lines)
    }

    fn file(&self, home: &Path) -> String {
        settings_file(home)
    }

    fn own_telemetry(&self, setup: &Setup) -> Result<Option<String>, String> {
        let file = settings_file(setup.home());
        let env = object_of(setup.current_value(&settings_target(&file, &[ENV_KEY]))?);
        let path = collector::state_path(&Paths::from_home(setup.home()));
        let state = collector::read_state(&path).unwrap_or_default();
        Ok(own_telemetry(setup, &file, &env, &state))
    }
}

/// The settings file as the manifest names it: below `~` when it is under the
/// home folder, else its full path.
fn settings_file(home: &Path) -> String {
    let path = claude_dir(home).join(SETTINGS_NAME);
    match path.strip_prefix(home) {
        Ok(below) => format!("~/{}", crate::util::paths::slash_path(below)),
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

/// The endpoint or login the user has for a collector of their own. The text
/// never holds a header value, which can be a login.
fn own_telemetry(
    setup: &Setup,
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
                && !setup.wrote(&settings_target(file, &[ENV_KEY, key]), current)
        })
    };
    let endpoint = telemetry_env::ENDPOINT_KEYS
        .iter()
        .find(|key| theirs(key))
        .and_then(|key| env.get(*key)?.as_str());
    if let Some(current) = endpoint {
        return Some(format!("telemetry going to {current}"));
    }
    let key = telemetry_env::HEADER_KEYS.iter().find(|key| theirs(key))?;
    Some(format!("telemetry headers in {key}"))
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

#[cfg(test)]
mod tests;
