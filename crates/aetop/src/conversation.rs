// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! What was said in a session: the prompts, the replies and one line for each
//! tool call. A harness reads it from its own transcript. The output of a tool
//! is left out, since it is long and may hold a secret.

use crate::harness::claude_code::source::read_lines;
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
    /// The base64 data of an image, whose text is `IMAGE_LABEL`. It is read
    /// from the transcript and the kept copy holds only the label.
    pub image: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The name shown beside a reply, such as `Claude`.
    pub agent: String,
    /// Oldest first.
    pub entries: Vec<Entry>,
}

/// Something a transcript records beside what was said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// The agent replaced its context with a summary at this time.
    Compacted(i64),
    /// This many tool calls failed.
    Failed(u64),
    /// The prompt tokens of a message of the main agent, at this time.
    Context(i64, u64),
}

/// What a transcript line says about a tool call. The output is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    Made { id: String, tool: String, at: i64 },
    Failed { id: String },
}

/// A conversation with its marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marked {
    pub conversation: Conversation,
    pub marks: Vec<Mark>,
    /// Whether `marks` can name failed tool calls. The kept copy and some
    /// harnesses cannot.
    pub knows_failures: bool,
}

/// The text of an entry that is an image.
pub const IMAGE_LABEL: &str = "[image]";

/// The data of the images among the parts of a message of Claude Code.
pub(crate) fn images_of(content: &Value) -> impl Iterator<Item = &str> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(|b| b.get("source")?.get("data")?.as_str())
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

/// The conversation of session `id`: from its transcript, else from what the
/// history kept of it.
pub fn read(paths: &crate::run::Paths, id: &str) -> Result<Conversation, String> {
    or_kept_copy(from_transcript(paths, id, false), paths, id).map(|m| m.conversation)
}

/// [`read`] with the marks of the transcript.
pub fn read_marked(paths: &crate::run::Paths, id: &str) -> Result<Marked, String> {
    or_kept_copy(from_transcript(paths, id, true), paths, id)
}

fn or_kept_copy(
    found: Option<Marked>,
    paths: &crate::run::Paths,
    id: &str,
) -> Result<Marked, String> {
    found
        .or_else(|| {
            let conversation = crate::history::read(&crate::history::path(paths), id)?;
            Some(Marked {
                conversation,
                marks: Vec::new(),
                knows_failures: false,
            })
        })
        .ok_or_else(|| "The transcript is gone, and no copy of it was kept.".to_string())
}

fn from_transcript(paths: &crate::run::Paths, id: &str, marked: bool) -> Option<Marked> {
    let (agent, harness, path) = crate::harness::registry().into_iter().find_map(|h| {
        let files = h.conversation_files(paths);
        let (_, path) = files.into_iter().find(|(of, _)| of == id)?;
        Some((h.speaker(), h, path))
    })?;
    let mut entries = Vec::new();
    // A resumed session repeats the lines it started from.
    let mut seen = std::collections::HashSet::new();
    let mut marks = Vec::new();
    let mut marks_seen = std::collections::HashSet::new();
    read_lines(&path, &mut |line| {
        for (key, entry) in harness.said(line) {
            if seen.insert(key) {
                entries.push(entry);
            }
        }
        if marked {
            for (key, mark) in harness.marks(line) {
                if marks_seen.insert(key) {
                    marks.push(mark);
                }
            }
        }
    });
    entries.sort_by_key(|e| e.at);
    Some(Marked {
        conversation: Conversation {
            agent: agent.to_string(),
            entries,
        },
        marks,
        knows_failures: harness.marks_failures(),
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
    fn a_transcript_is_read_once_and_a_missing_one_says_so() {
        // Arrange
        let home = crate::util::scratch_dir("conversation-read");
        let paths = crate::run::Paths::from_home(&home);
        let project = paths.claude_projects.join("-work");
        std::fs::create_dir_all(&project).unwrap();
        let line = json!({
            "type": "user", "uuid": "1", "timestamp": "2026-09-03T01:00:00.000Z",
            "message": {"content": "hi"},
        });
        std::fs::write(project.join("abc.jsonl"), format!("{line}\n{line}\n")).unwrap();

        // Act
        let found = read(&paths, "abc");
        let missing = read(&paths, "../abc");
        let _ = std::fs::remove_dir_all(&home);

        // Assert
        let found = found.unwrap();
        assert_eq!((found.agent.as_str(), found.entries.len()), ("Claude", 1));
        assert!(missing.unwrap_err().contains("no copy"));
    }
}
