// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The conversation in a Claude Code transcript, `<project>/<session>.jsonl`.

use super::source::{parse_iso8601_utc, str_field};
use crate::conversation::{
    block, call_line, images_of, text_of, without_blocks, Entry, Mark, Speaker, ToolCall,
    IMAGE_LABEL,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Blocks Claude Code adds to a prompt, which nobody typed.
const ADDED: [&str; 2] = ["system-reminder", "local-command-caveat"];
/// How a line starts that a program sent in the place of the user.
const NOT_TYPED: [&str; 3] = ["<task-notification>", "<local-command-", "<bash-"];
/// What the raw line of a tool result holds. Skipping those saves most of the
/// parsing, since they are the bulk of a transcript.
const TOOL_RESULT: &str = "\"type\":\"tool_result\"";
/// A tool result with this on its line holds an image, such as a screenshot.
const IMAGE: &str = "\"type\":\"image\"";

/// The transcripts right under each project. The folders below them hold the
/// sidechains of subagents.
pub(super) fn files(projects: &Path) -> Vec<(String, PathBuf)> {
    let children = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
    };
    children(projects)
        .flat_map(|project| children(&project))
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|path| Some((path.file_stem()?.to_str()?.to_string(), path)))
        .collect()
}

pub(super) fn said(line: &str) -> Vec<(String, Entry)> {
    if line.contains(TOOL_RESULT) && !line.contains(IMAGE) {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let uuid = str_field(&value, "uuid");
    if uuid.is_empty() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    line_entries(&value, &mut entries);
    entries
        .into_iter()
        .enumerate()
        .map(|(i, entry)| (format!("{uuid}:{i}"), entry))
        .collect()
}

/// What the raw line of a failed tool call holds.
const FAILED: &str = "\"is_error\":true";
/// What the raw line where the context was compacted holds.
const COMPACTED: &str = "\"compact_boundary\"";
/// What the raw line of a reply holds, with the token counts of its prompt.
const REPLY: &str = "\"type\":\"assistant\"";

/// What the raw line of a tool call holds.
const CALL: &str = "\"tool_use\"";

/// The calls of the main agent, and those that failed.
pub(super) fn tool_calls(line: &str) -> Vec<ToolCall> {
    if !line.contains(CALL) && !line.contains(FAILED) {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let sidechain = value.get("isSidechain").and_then(Value::as_bool) == Some(true);
    let at = parse_iso8601_utc(str_field(&value, "timestamp"));
    let (Some(at), false) = (at, sidechain) else {
        return Vec::new();
    };
    let parts = value.get("message").and_then(|m| m.get("content"));
    let parts = parts.and_then(Value::as_array).into_iter().flatten();
    parts
        .filter_map(|part| match str_field(part, "type") {
            "tool_use" => Some(ToolCall::Made {
                id: str_field(part, "id").to_string(),
                tool: str_field(part, "name").to_string(),
                at,
            }),
            "tool_result" if part.get("is_error").and_then(Value::as_bool) == Some(true) => {
                Some(ToolCall::Failed {
                    id: str_field(part, "tool_use_id").to_string(),
                })
            }
            _ => None,
        })
        .collect()
}

/// The compactions, the failed tool calls and the size of each prompt.
pub(super) fn marks(line: &str) -> Vec<(String, Mark)> {
    if ![FAILED, COMPACTED, REPLY].iter().any(|s| line.contains(s)) {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let uuid = str_field(&value, "uuid");
    let sidechain = value.get("isSidechain").and_then(Value::as_bool) == Some(true);
    let Some(at) = parse_iso8601_utc(str_field(&value, "timestamp")) else {
        return Vec::new();
    };
    if uuid.is_empty() || sidechain {
        return Vec::new();
    }
    let message = value.get("message");
    let mark = match str_field(&value, "type") {
        "system" if str_field(&value, "subtype") == "compact_boundary" => Mark::Compacted(at),
        "assistant" => {
            let usage = message.and_then(|m| m.get("usage"));
            let tokens = |key: &str| usage.and_then(|u| u.get(key)).and_then(Value::as_u64);
            let prompt = [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ]
            .iter()
            .filter_map(|key| tokens(key))
            .sum();
            Mark::Context(at, prompt)
        }
        "user" => {
            let parts = message.and_then(|m| m.get("content")?.as_array());
            let failed = parts
                .into_iter()
                .flatten()
                .filter(|p| p.get("is_error").and_then(Value::as_bool) == Some(true))
                .count();
            Mark::Failed(failed as u64)
        }
        _ => return Vec::new(),
    };
    match mark {
        // A reply Claude Code wrote itself has no prompt.
        Mark::Context(_, 0) | Mark::Failed(0) => Vec::new(),
        mark => vec![(uuid.to_string(), mark)],
    }
}

fn line_entries(line: &Value, out: &mut Vec<Entry>) {
    let is = |key: &str| line.get(key).and_then(Value::as_bool) == Some(true);
    if is("isMeta") || is("isSidechain") || is("isCompactSummary") || !from_the_user(line) {
        return;
    }
    let Some(at) = parse_iso8601_utc(str_field(line, "timestamp")) else {
        return;
    };
    let mut push = |speaker, text: String| {
        if !text.trim().is_empty() {
            let text = text.trim().to_string();
            out.push(Entry {
                at,
                speaker,
                text,
                image: None,
            });
        }
    };
    let content = line.get("message").and_then(|m| m.get("content"));
    match (str_field(line, "type"), content) {
        ("user", Some(content)) => {
            push(Speaker::You, typed(&text_of(content, "text")));
            out.extend(images_of(content).map(|data| picture(at, Speaker::You, data)));
            for part in content.as_array().into_iter().flatten() {
                let result = part.get("content").unwrap_or(&Value::Null);
                out.extend(images_of(result).map(|data| picture(at, Speaker::Tool, data)));
            }
        }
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
            let queued = str_field(sent, "type") == "queued_command" && from_the_user(sent);
            if let Some(prompt) = sent.get("prompt").filter(|_| queued) {
                push(Speaker::You, typed(&text_of(prompt, "text")));
                out.extend(images_of(prompt).map(|data| picture(at, Speaker::You, data)));
            }
        }
        _ => {}
    }
}

/// Whether nothing names another sender, such as a subagent that reports back.
/// Older transcripts name no sender.
fn from_the_user(sent: &Value) -> bool {
    let kind = sent.get("origin").and_then(|o| o.get("kind"));
    kind.and_then(Value::as_str).is_none_or(|k| k == "human")
}

fn picture(at: i64, speaker: Speaker, data: &str) -> Entry {
    Entry {
        at,
        speaker,
        text: IMAGE_LABEL.to_string(),
        image: Some(data.to_string()),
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
    fn a_line_marks_a_compaction_failed_tools_and_the_size_of_a_prompt() {
        let usage = json!({
            "input_tokens": 5, "cache_creation_input_tokens": 10,
            "cache_read_input_tokens": 100, "output_tokens": 7,
        });
        let reply = json!({ "message": { "usage": usage } });
        let aside = json!({ "isSidechain": true, "message": { "usage": usage } });
        let empty = json!({ "message": { "usage": { "input_tokens": 0 } } });
        let boundary = json!({ "subtype": "compact_boundary" });
        let results = json!({ "message": { "content": [
            { "type": "tool_result", "is_error": true },
            { "type": "tool_result", "is_error": false },
            { "type": "tool_result", "is_error": true },
        ] } });
        let at = parse_iso8601_utc("2026-09-03T01:00:01.000Z").unwrap();
        let of = |kind: &str, rest: &Value| marks(&line(kind, "u1", 1, rest.clone()));
        let one = |mark: Mark| vec![("u1".to_string(), mark)];

        assert_eq!(of("assistant", &reply), one(Mark::Context(at, 115)));
        assert_eq!(of("system", &boundary), one(Mark::Compacted(at)));
        assert_eq!(of("user", &results), one(Mark::Failed(2)));
        assert_eq!(of("assistant", &aside), []);
        assert_eq!(of("assistant", &empty), []);
        assert_eq!(marks("{\"type\":\"assistant\""), []);
        assert_eq!(marks("not json"), []);
    }

    #[test]
    fn images_of_a_prompt_and_of_a_tool_result_are_entries_of_their_own() {
        let image = json!({ "type": "image", "source": { "type": "base64", "data": "AAAA" } });
        let prompt = line(
            "user",
            "u1",
            1,
            json!({ "message": { "content": [{ "type": "text", "text": "look" }, image] } }),
        );
        let result = json!({ "type": "tool_result", "content": [image] });
        let tool = line(
            "user",
            "u2",
            2,
            json!({ "message": { "content": [result] } }),
        );

        let read: Vec<_> = [prompt, tool]
            .iter()
            .flat_map(|l| said(l))
            .map(|(_, e)| (e.speaker, e.text, e.image.is_some()))
            .collect();

        let label = IMAGE_LABEL.to_string();
        assert_eq!(
            read,
            [
                (Speaker::You, "look".to_string(), false),
                (Speaker::You, label.clone(), true),
                (Speaker::Tool, label, true),
            ]
        );
    }

    #[test]
    fn a_transcript_reads_as_what_was_typed_said_and_called() {
        // Arrange
        let dir = crate::util::scratch_dir("claude-conversation");
        let project = dir.join("-work-alpha");
        std::fs::create_dir_all(project.join("abc")).unwrap();
        std::fs::write(project.join("abc").join("sidechain.jsonl"), "").unwrap();
        std::fs::write(project.join("abc.jsonl"), "").unwrap();
        let content = |text: &str| json!({ "message": { "content": text } });
        let first = line(
            "user",
            "1",
            1,
            content("fix it<system-reminder>x</system-reminder>"),
        );
        let lines = [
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
                content("<task-notification>done</task-notification>"),
            ),
            line(
                "user",
                "4",
                4,
                content("<command-name>/ship</command-name><command-args>now</command-args>"),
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
                    "origin": {"kind": "human"},
                }}),
            ),
            line(
                "attachment",
                "8",
                8,
                json!({"attachment": {
                    "type": "queued_command", "prompt": "<agent-message>report</agent-message>",
                    "origin": {"kind": "peer"},
                }}),
            ),
            "not json".to_string(),
        ];
        // Act
        let found = files(&dir);
        let entries: Vec<(String, Entry)> = lines.iter().flat_map(|l| said(l)).collect();
        let _ = std::fs::remove_dir_all(&dir);

        // Assert
        assert_eq!(found, [("abc".to_string(), project.join("abc.jsonl"))]);
        let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["1:0", "4:0", "5:0", "5:1", "7:0"]);
        let got: Vec<(Speaker, &str)> = entries
            .iter()
            .map(|(_, e)| (e.speaker, e.text.as_str()))
            .collect();
        let want = [
            (Speaker::You, "fix it"),
            (Speaker::You, "/ship now"),
            (Speaker::Agent, "On it."),
            (Speaker::Tool, "Bash  ls"),
            (Speaker::You, "wait"),
        ];
        assert_eq!(got, want);
    }
}
