// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What was said in a session: the prompts, the replies and one line for each
//! tool call. A harness reads it from its own transcript on demand. The output
//! of a tool is left out, since it is long and may hold a secret.

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    You,
    Agent,
    /// A tool call of the agent.
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub at: i64,
    pub speaker: Speaker,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The name shown beside a reply, such as `Claude`.
    pub agent: &'static str,
    /// Oldest first.
    pub entries: Vec<Entry>,
}

/// The longest tool call line, in characters.
const MAX_CALL: usize = 200;
/// The inputs that say best what a call did, the most telling first.
const TELLING: [&str; 10] = [
    "description",
    "command",
    "cmd",
    "file_path",
    "path",
    "pattern",
    "query",
    "url",
    "skill",
    "prompt",
];

/// The conversation of session `id`, from the first harness that has it.
pub fn read(paths: &crate::run::Paths, id: &str) -> Result<Conversation, String> {
    // The id becomes part of a file name.
    let safe = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if id.is_empty() || !id.chars().all(safe) {
        return Err("The session id is not a file name.".to_string());
    }
    crate::harness::registry()
        .iter()
        .find_map(|h| h.conversation(paths, id))
        .ok_or_else(|| {
            "The transcript is not on this machine. Claude Code deletes old ones, and the usage stays."
                .to_string()
        })
}

/// `Bash  run the tests`: a tool with its most telling input.
pub(crate) fn call_line(name: &str, input: Option<&Value>) -> String {
    let what = match input {
        Some(Value::String(text)) => text.as_str(),
        Some(input) => TELLING
            .iter()
            .find_map(|key| input.get(key).and_then(Value::as_str))
            .unwrap_or(""),
        None => "",
    };
    let first = what.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = format!("{name}  {}", first.trim());
    crate::tui::fmt::fit(line.trim_end(), MAX_CALL)
}

/// The text of a message: a plain string, or its parts of type `part`.
pub(crate) fn text_of(content: &Value, part: &str) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some(part))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text without its `<tag>...</tag>` blocks.
pub(crate) fn without_blocks(text: &str, tag: &str) -> String {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find(&close) else {
            return out;
        };
        rest = &rest[start + len + close.len()..];
    }
    out.push_str(rest);
    out
}

/// The inside of the first `<tag>...</tag>` block.
pub(crate) fn block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    Some(rest.split_once(&format!("</{tag}>"))?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_call_reads_as_the_tool_and_its_most_telling_input() {
        for (input, want) in [
            (
                json!({"command": "ls", "description": "List files"}),
                "Bash  List files",
            ),
            (json!({"command": "\n  ls -l\npwd"}), "Bash  ls -l"),
            (json!("text(1)"), "Bash  text(1)"),
            (json!({"other": 1}), "Bash"),
        ] {
            assert_eq!(call_line("Bash", Some(&input)), want);
        }
        let long = json!({ "command": "x".repeat(900) });
        assert_eq!(call_line("Bash", Some(&long)).chars().count(), MAX_CALL);
    }

    #[test]
    fn blocks_are_cut_out_and_read() {
        assert_eq!(without_blocks("a<x>1</x>b<x>2</x>c", "x"), "abc");
        assert_eq!(without_blocks("a<x>never closed", "x"), "a");
        assert_eq!(block("<n>/clear</n><a></a>", "n"), Some("/clear"));
        assert_eq!(block("none", "n"), None);
    }

    #[test]
    fn an_id_that_is_a_path_is_refused() {
        let paths = crate::run::Paths::from_home(std::path::Path::new("/nowhere"));
        for id in ["", "../secret", "a/b", "a.b"] {
            assert!(
                read(&paths, id).unwrap_err().contains("not a file name"),
                "{id}"
            );
        }
        assert!(read(&paths, "abc-1")
            .unwrap_err()
            .contains("not on this machine"));
    }
}
