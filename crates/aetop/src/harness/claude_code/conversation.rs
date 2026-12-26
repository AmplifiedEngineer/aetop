// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The conversation in a Claude Code transcript, `<project>/<session>.jsonl`.

use super::source::{parse_iso8601_utc, read_lines, str_field};
use crate::conversation::{
    block, call_line, text_of, without_blocks, Conversation, Entry, Speaker,
};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Blocks Claude Code adds to a prompt, which nobody typed.
const ADDED: [&str; 2] = ["system-reminder", "local-command-caveat"];
/// How a line starts that a program sent in the place of the user.
const NOT_TYPED: [&str; 3] = ["<task-notification>", "<local-command-", "<bash-"];
/// What the raw line of a tool result holds. Skipping those saves most of the
/// parsing, since they are the bulk of a transcript.
const TOOL_RESULT: &str = "\"type\":\"tool_result\"";

fn transcript(projects: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.jsonl");
    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|project| project.path().join(&name))
        .find(|path| path.is_file())
}

pub(super) fn read(projects: &Path, id: &str) -> Option<Conversation> {
    let path = transcript(projects, id)?;
    let mut entries = Vec::new();
    // A resumed session repeats the lines it started from.
    let mut seen = HashSet::new();
    read_lines(&path, &mut |line| {
        if line.contains(TOOL_RESULT) {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let uuid = str_field(&value, "uuid");
        if uuid.is_empty() || !seen.insert(uuid.to_string()) {
            return;
        }
        line_entries(&value, &mut entries);
    });
    entries.sort_by_key(|e| e.at);
    Some(Conversation {
        agent: "Claude",
        entries,
    })
}

fn line_entries(line: &Value, out: &mut Vec<Entry>) {
    let is = |key: &str| line.get(key).and_then(Value::as_bool) == Some(true);
    if is("isMeta") || is("isSidechain") || is("isCompactSummary") {
        return;
    }
    let Some(at) = parse_iso8601_utc(str_field(line, "timestamp")) else {
        return;
    };
    let mut push = |speaker, text: String| {
        if !text.trim().is_empty() {
            let text = text.trim().to_string();
            out.push(Entry { at, speaker, text });
        }
    };
    let content = line.get("message").and_then(|m| m.get("content"));
    match (str_field(line, "type"), content) {
        ("user", Some(content)) => push(Speaker::You, typed(&text_of(content, "text"))),
        ("assistant", Some(content)) => {
            for part in content.as_array().into_iter().flatten() {
                match str_field(part, "type") {
                    "text" => push(Speaker::Agent, str_field(part, "text").to_string()),
                    "tool_use" => {
                        let call = call_line(str_field(part, "name"), part.get("input"));
                        push(Speaker::Tool, call);
                    }
                    _ => {}
                }
            }
        }
        // A prompt sent while the agent worked.
        ("attachment", _) => {
            let Some(sent) = line.get("attachment") else {
                return;
            };
            let queued = str_field(sent, "type") == "queued_command";
            if let Some(prompt) = sent.get("prompt").filter(|_| queued) {
                push(Speaker::You, typed(&text_of(prompt, "text")));
            }
        }
        _ => {}
    }
}

/// What the user typed of a prompt, empty for one a program sent.
fn typed(text: &str) -> String {
    let text = ADDED
        .iter()
        .fold(text.to_string(), |text, tag| without_blocks(&text, tag));
    let text = text.trim();
    if let Some(command) = block(text, "command-name") {
        let args = block(text, "command-args").unwrap_or("");
        return format!("/{} {args}", command.trim_start_matches('/'));
    }
    if NOT_TYPED.iter().any(|start| text.starts_with(start)) {
        return String::new();
    }
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(kind: &str, uuid: &str, second: u32, rest: Value) -> String {
        let mut line = json!({
            "type": kind, "uuid": uuid, "timestamp": format!("2026-09-03T01:00:{second:02}.000Z"),
        });
        for (key, value) in rest.as_object().unwrap() {
            line[key] = value.clone();
        }
        line.to_string()
    }

    #[test]
    fn a_transcript_reads_as_what_was_typed_said_and_called() {
        // Arrange
        let dir = crate::util::scratch_dir("claude-conversation");
        let project = dir.join("-work-alpha");
        std::fs::create_dir_all(&project).unwrap();
        let said = |text: &str| json!({ "message": { "content": text } });
        let first = line(
            "user",
            "1",
            1,
            said("fix it<system-reminder>x</system-reminder>"),
        );
        let lines = [
            first.clone(),
            first,
            line(
                "user",
                "2",
                2,
                json!({"isMeta": true, "message": {"content": "hidden"}}),
            ),
            line(
                "user",
                "3",
                3,
                said("<task-notification>done</task-notification>"),
            ),
            line(
                "user",
                "4",
                4,
                said("<command-name>/ship</command-name><command-args>now</command-args>"),
            ),
            line(
                "assistant",
                "5",
                5,
                json!({"message": {"content": [
                    {"type": "thinking", "thinking": "hidden"},
                    {"type": "text", "text": "On it."},
                    {"type": "tool_use", "name": "Bash", "input": {"command": "ls"}},
                ]}}),
            ),
            line(
                "user",
                "6",
                6,
                json!({"message": {"content": [
                    {"type": "tool_result", "content": "hidden"},
                ]}}),
            ),
            line(
                "attachment",
                "7",
                7,
                json!({"attachment": {
                    "type": "queued_command", "prompt": [{"type": "text", "text": "wait"}],
                }}),
            ),
            "not json".to_string(),
        ];
        std::fs::write(project.join("abc.jsonl"), lines.join("\n")).unwrap();

        // Act
        let read_back = read(&dir, "abc").unwrap();
        let missing = read(&dir, "other");
        let _ = std::fs::remove_dir_all(&dir);

        // Assert
        let got: Vec<(Speaker, &str)> = read_back
            .entries
            .iter()
            .map(|e| (e.speaker, e.text.as_str()))
            .collect();
        let want = [
            (Speaker::You, "fix it"),
            (Speaker::You, "/ship now"),
            (Speaker::Agent, "On it."),
            (Speaker::Tool, "Bash  ls"),
            (Speaker::You, "wait"),
        ];
        assert_eq!(got, want);
        assert_eq!(missing, None);
    }
}
