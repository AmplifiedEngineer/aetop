// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The conversation in a Codex rollout. Its `response_item` lines hold the
//! messages and the calls.

use super::source::{file_session_id, is_rollout};
use crate::conversation::{call_line, text_of, Entry, Mark, Speaker, IMAGE_LABEL};
use crate::harness::claude_code::source::{collect_jsonl, parse_iso8601_utc, str_field};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// How the messages start that Codex sends in the place of the user.
const NOT_TYPED: [&str; 2] = ["# AGENTS.md instructions", "<"];
/// The characters of a message that tell it from another of the same time.
const KEY_TEXT: usize = 64;

pub(super) fn files(sessions: &Path) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    collect_jsonl(sessions, &mut files);
    files.retain(|f| is_rollout(f));
    files
        .into_iter()
        .map(|f| (file_session_id(&f), f))
        .collect()
}

/// A line may have no id, so its key is its time and how its text starts.
pub(super) fn said(line: &str) -> Vec<(String, Entry)> {
    if !line.contains("\"response_item\"") {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let pictures = images(&value);
    let Some(entry) = entry(&value).or_else(|| pictures.first().cloned()) else {
        return Vec::new();
    };
    let call = value.get("payload").map_or("", |p| str_field(p, "call_id"));
    let start: String = entry.text.chars().take(KEY_TEXT).collect();
    let time = str_field(&value, "timestamp");
    let key = format!("{time}:{call}:{start}");
    let rest = usize::from(entry.image.is_some());
    let mut out = vec![(key.clone(), entry)];
    for (i, picture) in pictures.into_iter().enumerate().skip(rest) {
        out.push((format!("{key}:{i}"), picture));
    }
    out
}

/// The compactions. The prompt sizes come from the usage rows, since a rollout
/// holds one agent only.
pub(super) fn marks(line: &str) -> Vec<(String, Mark)> {
    if !line.contains("\"compacted\"") {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let time = str_field(&value, "timestamp");
    match parse_iso8601_utc(time) {
        Some(at) if str_field(&value, "type") == "compacted" => {
            vec![(time.to_string(), Mark::Compacted(at))]
        }
        _ => Vec::new(),
    }
}

/// The images of a prompt, which Codex keeps as data addresses.
fn images(line: &Value) -> Vec<Entry> {
    let Some(at) = parse_iso8601_utc(str_field(line, "timestamp")) else {
        return Vec::new();
    };
    let content = line.get("payload").and_then(|p| p.get("content"));
    content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|b| str_field(b, "type") == "input_image")
        .filter_map(|b| str_field(b, "image_url").split_once(";base64,"))
        .map(|(_, data)| Entry {
            at,
            speaker: Speaker::You,
            text: IMAGE_LABEL.to_string(),
            image: Some(data.to_string()),
        })
        .collect()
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
    (!text.is_empty()).then_some(Entry {
        at,
        speaker,
        text,
        image: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_compacted_line_marks_a_compaction() {
        let time = "2026-09-03T01:00:00.000Z";
        let of = |kind: &str| {
            marks(
                &json!({"timestamp": time, "type": kind, "payload": {"was": "compacted"}})
                    .to_string(),
            )
        };
        let at = parse_iso8601_utc(time).unwrap();

        assert_eq!(of("compacted"), [(time.to_string(), Mark::Compacted(at))]);
        assert_eq!(of("response_item"), []);
    }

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
        std::fs::write(&file, "").unwrap();
        std::fs::write(dir.join("other.jsonl"), "").unwrap();

        // Act
        let found = files(&dir);
        let entries: Vec<(String, Entry)> = lines.iter().flat_map(|l| said(l)).collect();
        let _ = std::fs::remove_dir_all(&dir);

        // Assert
        assert_eq!(found, [(id.to_string(), file)]);
        let got: Vec<(Speaker, &str)> = entries
            .iter()
            .map(|(_, e)| (e.speaker, e.text.as_str()))
            .collect();
        let want = [
            (Speaker::You, "fix it"),
            (Speaker::Agent, "On it."),
            (Speaker::Tool, "shell  ls"),
        ];
        assert_eq!(got, want);
    }
}
