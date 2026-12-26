// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The conversation in a Codex rollout. Its `response_item` lines hold the
//! messages and the calls.

use super::source::{file_session_id, is_rollout};
use crate::conversation::{call_line, text_of, Conversation, Entry, Speaker};
use crate::harness::claude_code::source::{
    collect_jsonl, parse_iso8601_utc, read_lines, str_field,
};
use serde_json::Value;
use std::path::Path;

/// How the messages start that Codex sends in the place of the user.
const NOT_TYPED: [&str; 2] = ["# AGENTS.md instructions", "<"];

pub(super) fn read(sessions: &Path, id: &str) -> Option<Conversation> {
    let mut files = Vec::new();
    collect_jsonl(sessions, &mut files);
    let path = files
        .into_iter()
        .find(|f| is_rollout(f) && file_session_id(f) == id)?;
    let mut entries = Vec::new();
    read_lines(&path, &mut |line| {
        if !line.contains("\"response_item\"") {
            return;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            entries.extend(entry(&value));
        }
    });
    Some(Conversation {
        agent: "Codex",
        entries,
    })
}

fn entry(line: &Value) -> Option<Entry> {
    let at = parse_iso8601_utc(str_field(line, "timestamp"))?;
    let item = line.get("payload")?;
    let content = item.get("content").unwrap_or(&Value::Null);
    let (speaker, text) = match (str_field(item, "type"), str_field(item, "role")) {
        ("message", "user") => {
            let text = text_of(content, "input_text");
            if NOT_TYPED.iter().any(|start| text.starts_with(start)) {
                return None;
            }
            (Speaker::You, text)
        }
        ("message", "assistant") => (Speaker::Agent, text_of(content, "output_text")),
        ("custom_tool_call", _) => {
            let call = call_line(str_field(item, "name"), item.get("input"));
            (Speaker::Tool, call)
        }
        ("function_call", _) => {
            // The arguments are JSON inside a string.
            let input = serde_json::from_str::<Value>(str_field(item, "arguments")).ok();
            (
                Speaker::Tool,
                call_line(str_field(item, "name"), input.as_ref()),
            )
        }
        _ => return None,
    };
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(Entry { at, speaker, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_rollout_reads_as_what_was_typed_said_and_called() {
        // Arrange
        let dir = crate::util::scratch_dir("codex-conversation");
        std::fs::create_dir_all(&dir).unwrap();
        let id = "0199aaaa-0000-7000-8000-000000000001";
        let item = |payload: Value| {
            json!({"timestamp": "2026-09-03T01:00:00.000Z", "type": "response_item", "payload": payload})
                .to_string()
        };
        let message = |role: &str, part: &str, text: &str| {
            item(
                json!({"type": "message", "role": role, "content": [{"type": part, "text": text}]}),
            )
        };
        let lines = [
            message("developer", "input_text", "hidden"),
            message("user", "input_text", "# AGENTS.md instructions for /work"),
            message("user", "input_text", "<skill>hidden</skill>"),
            message("user", "input_text", "fix it"),
            message("assistant", "output_text", "On it."),
            item(
                json!({"type": "function_call", "name": "shell", "arguments": "{\"cmd\":\"ls\"}"}),
            ),
            item(json!({"type": "custom_tool_call_output", "output": "hidden"})),
        ];
        let file = dir.join(format!("rollout-2026-09-03T01-00-00-{id}.jsonl"));
        std::fs::write(file, lines.join("\n")).unwrap();

        // Act
        let read_back = read(&dir, id).unwrap();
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
            (Speaker::Agent, "On it."),
            (Speaker::Tool, "shell  ls"),
        ];
        assert_eq!(got, want);
        assert_eq!(missing, None);
    }
}
