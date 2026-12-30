// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The model that writes the tips, run through an agent the user already has:
//! GPT Luna through `codex` or Haiku through `claude`, the cheapest that
//! answers. The run has no tools, reads no settings and keeps no session.

use crate::hook::{PROBE_ON, PROBE_VAR};
use crate::run::Paths;
use crate::tui::fmt::fit;
use crate::tui::session_details::one_line;
use crate::util::atomic::ensure_private_dir;
use crate::util::command::{CommandRunner, CommandSpec};
use serde::Deserialize;
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PROMPT: &str = include_str!("prompt.txt");
const SCHEMA: &str = include_str!("schema.json");
const SCHEMA_FILE: &str = "schema.json";
const PROMPT_FILE: &str = "prompt.txt";
/// The folder the model runs in, under the usage database's folder. It holds
/// no project, so no project's settings load.
const RUN_DIR: &str = "insights";
const TIMEOUT: Duration = Duration::from_secs(120);
/// Low gave the same tips as high in a test on real sessions.
const EFFORT: &str = "low";
/// The characters shown of a reason.
const REASON_TEXT: usize = 160;
const HAIKU: &str = "haiku";
const LUNA: &str = "gpt-6-luna";
/// What `codex` says when the plan has no usage left.
const CODEX_LIMIT: &str = "hit your usage limit";
/// Follows the name of a model that answered in place of `codex` at its limit.
const LIMIT_NOTE: &str = " (Codex limit reached)";
/// Hooks and telemetry are off, so the run never counts as a session.
const CLAUDE_SETTINGS: &str =
    r#"{"disableAllHooks":true,"env":{"CLAUDE_CODE_ENABLE_TELEMETRY":"0"}}"#;

/// One tip as the model gave it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Said {
    pub finding: String,
    #[serde(default)]
    pub prompts: Vec<String>,
    pub title: String,
    pub text: String,
}

#[derive(Deserialize)]
struct Reply {
    tips: Vec<Said>,
}

/// Leaves out of `codex` what a run without tools does not need, about 12,000
/// tokens of instructions and tool descriptions.
const LEAN_CODEX: [&str; 15] = [
    "web_search=\"disabled\"",
    "include_permissions_instructions=false",
    "include_apps_instructions=false",
    "include_environment_context=false",
    "skills.include_instructions=false",
    "project_doc_max_bytes=0",
    "features.shell_tool=false",
    "features.unified_exec=false",
    "features.apps=false",
    "features.plugins=false",
    "features.image_generation=false",
    "features.view_image=false",
    "features.goals=false",
    "features.sleep_tool=false",
    "features.tool_suggest=false",
];

/// The ways to ask, the cheapest first: about $0.0005, $0.0010 and $0.0014 a
/// run on real sessions.
#[derive(Clone, Copy, PartialEq)]
enum Agent {
    Codex,
    Claude,
    /// `codex` with its own instructions and tools, for a version that refuses
    /// the settings of the lean run.
    PlainCodex,
}

pub(super) struct Writer {
    agent: Agent,
    program: PathBuf,
    workdir: PathBuf,
}

/// The tips from the first of `writers` that answers, with its name. One can
/// be installed and not logged in.
pub(super) fn ask_first<R: CommandRunner>(
    writers: &[Writer],
    runner: &R,
    packet: &str,
) -> Result<(Vec<Said>, String), String> {
    let mut failed: Vec<String> = Vec::new();
    for writer in writers {
        match writer.ask(runner, packet) {
            Ok(tips) => {
                let limited = failed.iter().any(|why| why.contains(CODEX_LIMIT));
                let note = if limited { LIMIT_NOTE } else { "" };
                return Ok((tips, format!("{}{note}", writer.name())));
            }
            Err(why) => failed.push(why),
        }
    }
    Err(failed.join("; "))
}

fn program_in(search: &OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(search)
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

impl Writer {
    /// The agents of this machine, in the order to try them.
    pub(super) fn all(paths: &Paths, search: &OsStr) -> Vec<Writer> {
        let codex = program_in(search, "codex");
        let claude =
            crate::config::claude_command(&paths.home).or_else(|| program_in(search, "claude"));
        let data = paths.db.parent().unwrap_or_else(|| Path::new("."));
        [
            (Agent::Codex, codex.clone()),
            (Agent::Claude, claude),
            (Agent::PlainCodex, codex),
        ]
        .into_iter()
        .filter_map(|(agent, program)| {
            Some(Writer {
                agent,
                program: program?,
                workdir: data.join(RUN_DIR),
            })
        })
        .collect()
    }

    fn name(&self) -> &'static str {
        match self.agent {
            Agent::Claude => "Haiku",
            Agent::Codex | Agent::PlainCodex => "GPT Luna",
        }
    }

    fn claude_args() -> Vec<String> {
        let args = [
            "-p",
            "--model",
            HAIKU,
            "--effort",
            EFFORT,
            "--tools",
            "",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--output-format",
            "json",
            "--json-schema",
            SCHEMA,
            "--system-prompt",
            PROMPT,
            "--settings",
            CLAUDE_SETTINGS,
        ];
        args.map(String::from).to_vec()
    }

    fn codex_args(&self) -> Vec<String> {
        let schema = self.workdir.join(SCHEMA_FILE);
        let effort = format!("model_reasoning_effort=\"{EFFORT}\"");
        let mut args: Vec<String> = [
            "exec",
            "--model",
            LUNA,
            "--config",
            &effort,
            "--sandbox",
            "read-only",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--output-schema",
            &schema.to_string_lossy(),
            "--json",
        ]
        .map(String::from)
        .to_vec();
        if self.agent == Agent::Codex {
            let prompt = self.workdir.join(PROMPT_FILE);
            // A JSON string is a TOML string too.
            let prompt = Value::from(prompt.to_string_lossy());
            args.push("--no-subagents".into());
            args.extend([
                "--config".into(),
                format!("model_instructions_file={prompt}"),
            ]);
            for setting in LEAN_CODEX {
                args.extend(["--config".into(), setting.into()]);
            }
        }
        args.push("-".into());
        args
    }

    fn run<R: CommandRunner>(
        &self,
        runner: &R,
        args: Vec<String>,
        input: String,
    ) -> Result<Vec<Said>, String> {
        let output = runner
            .run(&CommandSpec {
                program: self.program.clone(),
                args,
                env: vec![(PROBE_VAR.to_string(), PROBE_ON.to_string())],
                cwd: Some(self.workdir.clone()),
                timeout: TIMEOUT,
                input: Some(input),
            })
            .map_err(|e| format!("`{}`: {e}", self.program.display()))?;
        let reply = match self.agent {
            Agent::Claude => claude_reply(&output.stdout),
            Agent::Codex | Agent::PlainCodex => codex_reply(&output.stdout),
        };
        match reply {
            Some(reply) if output.success => Ok(reply.tips),
            _ => {
                let said = match self.agent {
                    Agent::Claude => claude_reason(&output.stdout),
                    Agent::Codex | Agent::PlainCodex => codex_reason(&output.stdout),
                };
                let why = said.map_or_else(String::new, |r| format!(": {r}"));
                Err(format!("{} gave no answer{why}", self.name()))
            }
        }
    }

    /// Sends `packet` and gives back the tips.
    fn ask<R: CommandRunner>(&self, runner: &R, packet: &str) -> Result<Vec<Said>, String> {
        ensure_private_dir(&self.workdir).map_err(|e| e.to_string())?;
        for (name, text) in [(SCHEMA_FILE, SCHEMA), (PROMPT_FILE, PROMPT)] {
            std::fs::write(self.workdir.join(name), text).map_err(|e| e.to_string())?;
        }
        let packet = packet.to_string();
        match self.agent {
            Agent::Codex => self.run(runner, self.codex_args(), packet),
            Agent::Claude => self.run(runner, Self::claude_args(), packet),
            Agent::PlainCodex => {
                let input = format!("{PROMPT}\nThe JSON:\n{packet}");
                self.run(runner, self.codex_args(), input)
            }
        }
    }
}

/// Why `claude` could not answer, in its own words.
fn claude_reason(stdout: &str) -> Option<String> {
    let said: Value = serde_json::from_str(stdout).ok()?;
    let failed = said.get("is_error")?.as_bool()?;
    let text = said.get("result")?.as_str()?;
    failed.then(|| fit(&one_line(text), REASON_TEXT))
}

/// Why `codex` could not answer, in its own words, from the event lines of
/// `codex exec --json`.
fn codex_reason(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let event: Value = serde_json::from_str(line).ok()?;
        let text = event.get("error")?.get("message")?.as_str()?;
        Some(fit(&one_line(text), REASON_TEXT))
    })
}

fn claude_reply(stdout: &str) -> Option<Reply> {
    let mut said: Value = serde_json::from_str(stdout).ok()?;
    serde_json::from_value(said.get_mut("structured_output")?.take()).ok()
}

/// The last message in the event lines of `codex exec --json`.
fn codex_reply(stdout: &str) -> Option<Reply> {
    let mut messages = stdout.lines().filter_map(|line| {
        let event: Value = serde_json::from_str(line).ok()?;
        let item = event.get("item")?;
        if item.get("type")?.as_str()? != "agent_message" {
            return None;
        }
        Some(item.get("text")?.as_str()?.to_string())
    });
    serde_json::from_str(&messages.next_back()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_told_in_the_words_of_the_agent() {
        let failed = r#"{"is_error":true,"result":"Not logged in\nPlease run /login"}"#;

        assert_eq!(
            claude_reason(failed).as_deref(),
            Some("Not logged in Please run /login")
        );
        assert_eq!(claude_reason(r#"{"is_error":false,"result":"ok"}"#), None);
        assert_eq!(claude_reason("not json"), None);

        let failed = "{\"type\":\"turn.started\"}\n{\"type\":\"turn.failed\",\"error\":{\"message\":\"No\\nplan\"}}";
        assert_eq!(codex_reason(failed).as_deref(), Some("No plan"));
        assert_eq!(codex_reason("not json"), None);
    }
}
