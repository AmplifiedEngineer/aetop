// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! How far a long-running process has read each transcript. The terminal view
//! ingests every few seconds and an active transcript can hold tens of
//! megabytes, so it reads the lines added since its last pass. The progress
//! lives in memory only: a new process starts from the store's watermark.

use crate::harness::claude_code::source::{modified_before, read_lines_in};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What earlier lines of a session file say about the lines after them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionContext {
    pub(crate) id: String,
    pub(crate) cwd: String,
    pub(crate) branch: String,
    pub(crate) model: String,
    pub(crate) effort: String,
    pub(crate) last_total: Option<u64>,
}

/// One file as it was at its last read.
#[derive(Debug, Clone)]
pub(crate) struct FileProgress {
    len: u64,
    modified: Option<SystemTime>,
    /// The end of the last whole line read.
    offset: u64,
    context: SessionContext,
}

/// The progress over the files of one source.
#[derive(Debug, Default)]
pub struct SourceProgress {
    watermark: i64,
    files: HashMap<PathBuf, FileProgress>,
    /// The files the last pass read.
    read: Vec<PathBuf>,
}

/// The progress of every source, and the agent names already looked for.
#[derive(Debug, Default)]
pub struct ReadProgress {
    sources: HashMap<String, SourceProgress>,
    pub(crate) names_tried: HashMap<String, HashSet<String>>,
}

impl ReadProgress {
    pub(crate) fn of(&mut self, source: &str) -> &mut SourceProgress {
        self.sources.entry(source.to_string()).or_default()
    }

    /// Every file the last pass read, over all sources.
    pub(crate) fn files_read(&self) -> Vec<PathBuf> {
        self.sources
            .values()
            .flat_map(|source| source.read.iter().cloned())
            .collect()
    }
}

impl SourceProgress {
    /// Starts a pass. A watermark that went back means the history was
    /// deleted, so every file counts as unread again.
    pub(crate) fn begin(&mut self, watermark: i64) {
        if watermark < self.watermark {
            self.files.clear();
        }
        self.watermark = watermark;
        self.read.clear();
    }

    /// Drops the progress, for a pass whose events were not stored.
    pub(crate) fn forget(&mut self) {
        self.files.clear();
    }

    pub(crate) fn read_any(&self) -> bool {
        !self.read.is_empty()
    }

    /// Keeps the files that can hold events not read yet, and drops the
    /// progress of files too old to matter.
    pub(crate) fn retain_unread(&mut self, files: &mut Vec<PathBuf>, watermark: i64) {
        files.retain(|f| !modified_before(f, watermark));
        let current: HashSet<&PathBuf> = files.iter().collect();
        self.files.retain(|path, _| current.contains(path));
        files.retain(|path| match (self.files.get(path), stat(path)) {
            (Some(known), Some((len, modified))) => known.len != len || known.modified != modified,
            _ => true,
        });
    }

    pub(crate) fn known(&self, path: &Path) -> Option<&FileProgress> {
        self.files.get(path)
    }

    pub(crate) fn record(&mut self, path: PathBuf, progress: FileProgress) {
        self.read.push(path.clone());
        self.files.insert(path, progress);
    }
}

fn stat(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// Calls `f` for each line after the known progress, with the context those
/// earlier lines left, and returns the new progress. A file that shrank or no
/// longer has a line end at the known offset was rewritten, so it is read from
/// the start with the context `fresh` gives. `None` when it cannot be opened.
pub(crate) fn read_new_lines(
    path: &Path,
    known: Option<&FileProgress>,
    fresh: impl FnOnce() -> SessionContext,
    f: &mut dyn FnMut(&str, &mut SessionContext),
) -> Option<FileProgress> {
    // Before the read, so a line appended during it shows as a change later.
    let (len, modified) = stat(path)?;
    let mut file = File::open(path).ok()?;
    let resumed = known.filter(|k| k.offset <= len && line_ends_at(&mut file, k.offset));
    let (offset, mut context) = match resumed {
        Some(k) => (k.offset, k.context.clone()),
        None => (0, fresh()),
    };
    file.seek(SeekFrom::Start(offset)).ok()?;
    let whole = read_lines_in(&mut BufReader::new(file), &mut |line| f(line, &mut context));
    Some(FileProgress {
        len,
        modified,
        offset: offset + whole,
        context,
    })
}

fn line_ends_at(file: &mut File, offset: u64) -> bool {
    let Some(last) = offset.checked_sub(1) else {
        return true;
    };
    let mut byte = [0];
    file.seek(SeekFrom::Start(last)).is_ok() && file.read_exact(&mut byte).is_ok() && byte == *b"\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch_file(tag: &str) -> PathBuf {
        let dir = crate::util::scratch_dir(tag);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("t.jsonl")
    }

    /// Reads `path` on from `known` and returns the lines and the progress.
    fn read(path: &Path, known: Option<&FileProgress>) -> (Vec<String>, FileProgress) {
        let mut lines = Vec::new();
        let progress = read_new_lines(path, known, SessionContext::default, &mut |line, ctx| {
            ctx.id = line.to_string();
            lines.push(line.to_string());
        });
        (lines, progress.unwrap())
    }

    fn append(path: &Path, text: &str) {
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn a_second_read_gives_only_the_added_lines_and_keeps_the_context() {
        // Arrange
        let path = scratch_file("progress-added");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let (first, progress) = read(&path, None);

        // Act
        append(&path, "three\n");
        let (added, after) = read(&path, Some(&progress));
        let (nothing, _) = read(&path, Some(&after));

        // Assert
        assert_eq!(first, ["one", "two"]);
        assert_eq!(progress.context.id, "two");
        assert_eq!(added, ["three"]);
        assert!(nothing.is_empty());
    }

    #[test]
    fn a_line_caught_half_written_is_read_again_once_it_is_whole() {
        let path = scratch_file("progress-half");
        std::fs::write(&path, "one\ntw").unwrap();
        let (_, progress) = read(&path, None);
        append(&path, "o\n");
        assert_eq!(read(&path, Some(&progress)).0, ["two"]);
    }

    #[test]
    fn a_rewritten_file_is_read_from_the_start() {
        let path = scratch_file("progress-rewritten");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let (_, progress) = read(&path, None);
        for text in ["new\n", "a much longer first line\nsecond\n"] {
            std::fs::write(&path, text).unwrap();
            let expected: Vec<&str> = text.lines().collect();
            assert_eq!(read(&path, Some(&progress)).0, expected);
        }
    }

    #[test]
    fn an_unchanged_file_is_skipped_until_it_grows_or_the_history_is_deleted() {
        // Arrange
        let path = scratch_file("progress-skip");
        std::fs::write(&path, "one\n").unwrap();
        let mut source = SourceProgress::default();
        source.begin(5);
        source.record(path.clone(), read(&path, None).1);
        let unread = |source: &mut SourceProgress| {
            let mut files = vec![path.clone()];
            source.retain_unread(&mut files, 5);
            files.len()
        };

        // Act and assert
        assert_eq!(unread(&mut source), 0);
        append(&path, "two\n");
        assert_eq!(unread(&mut source), 1);
        source.record(path.clone(), read(&path, None).1);
        assert_eq!(unread(&mut source), 0);
        source.begin(0);
        assert_eq!(unread(&mut source), 1);
    }

    /// The stored usage and tool rows, whatever order they came in.
    fn rows(conn: &crate::util::store::Connection) -> (Vec<String>, Vec<String>) {
        let mut usage: Vec<String> =
            crate::db::load_transcript_events_of_sessions(conn, &sessions(conn))
                .unwrap()
                .into_iter()
                .map(|e| {
                    // Each test database makes its own machine id.
                    let machine = String::new();
                    format!("{:?}", crate::UsageEvent { machine, ..e })
                })
                .collect();
        let mut tools: Vec<String> = crate::db::load_tool_events(conn)
            .unwrap()
            .iter()
            .map(|e| format!("{e:?}"))
            .collect();
        usage.sort();
        tools.sort();
        (usage, tools)
    }

    fn sessions(conn: &crate::util::store::Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT DISTINCT session_id FROM usage_events ORDER BY 1")
            .unwrap();
        let ids = stmt.query_map([], |r| r.get(0)).unwrap();
        ids.collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn a_transcript_read_line_by_line_stores_the_rows_of_one_full_read() {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/usage");
        let claude = |root: &Path| -> Box<dyn crate::UsageSource> {
            Box::new(crate::harness::claude_code::source::ClaudeCodeSource::new(
                root.into(),
            ))
        };
        let codex = |root: &Path| -> Box<dyn crate::UsageSource> {
            Box::new(crate::harness::codex::source::CodexSource::new(root.into()))
        };
        type Make<'a> = &'a dyn Fn(&Path) -> Box<dyn crate::UsageSource>;
        let cases: [(&str, Make<'_>); 2] = [("usage", &claude), ("codex", &codex)];
        for (name, make) in cases {
            // Arrange
            let from = fixtures.join(name);
            let dir = crate::util::scratch_dir(&format!("progress-same-{name}"));
            let mut files = Vec::new();
            crate::harness::claude_code::source::collect_jsonl(&from, &mut files);
            files.sort();
            let whole = crate::db::open_db(&dir.join("whole.db")).unwrap();
            crate::ingest::ingest(&*make(&from), "a", &whole).unwrap();
            let parts = crate::db::open_db(&dir.join("parts.db")).unwrap();
            let source = make(&dir.join("copy"));
            let mut progress = SourceProgress::default();

            // Act
            for file in &files {
                let copy = dir.join("copy").join(file.strip_prefix(&from).unwrap());
                std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
                std::fs::write(&copy, "").unwrap();
                for line in std::fs::read(file)
                    .unwrap()
                    .split_inclusive(|b| *b == b'\n')
                {
                    append(&copy, &String::from_utf8_lossy(line));
                    crate::ingest::ingest_new(&*source, "a", &parts, &mut progress).unwrap();
                }
            }

            // Assert
            assert!(!rows(&whole).0.is_empty(), "{name}");
            assert_eq!(rows(&parts), rows(&whole), "{name}");
        }
    }
}
