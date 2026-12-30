// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The kept conversations: a copy of what was said in the last days, so a
//! session stays readable after its agent deletes the transcript. It has a
//! file of its own, `history.db`, which the sync and the backups of the usage
//! store never read.

use crate::conversation::{Conversation, Entry, Speaker, ToolCall};
use crate::harness::claude_code::source::{modified_before, read_lines_in};
use crate::harness::{registry, Harness};
use crate::run::Paths;
use crate::util::atomic::{ensure_private_dir, make_db_file_private};
use crate::util::store::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::io::{BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FILE_NAME: &str = "history.db";
/// How long a write waits on another process.
const WRITE_WAIT: Duration = Duration::from_secs(5);
const READ_WAIT: Duration = Duration::from_millis(300);
/// How often the transcripts are looked at for new lines.
const EVERY: Duration = Duration::from_secs(60);
const SECONDS_PER_DAY: i64 = 86_400;
/// `secure_delete` overwrites what is removed, so an old prompt does not stay
/// in a free page of the file.
const SCHEMA_SQL: &str = "
PRAGMA journal_mode = WAL;
PRAGMA secure_delete = ON;
CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY,
    read_to INTEGER NOT NULL,
    since INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS entries (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    key TEXT NOT NULL,
    agent TEXT NOT NULL,
    timestamp INTEGER NOT NULL,
    speaker TEXT NOT NULL CHECK(speaker IN ('you','agent','tool')),
    text TEXT NOT NULL,
    UNIQUE (session_id, key)
);
CREATE INDEX IF NOT EXISTS entries_by_time ON entries (timestamp);
CREATE TABLE IF NOT EXISTS insights (
    session_id TEXT PRIMARY KEY,
    tried_at INTEGER NOT NULL,
    last_message INTEGER NOT NULL,
    at INTEGER,
    author TEXT,
    tips TEXT
);";

/// The tool calls and whether each one failed, without its output.
const CALLS_SQL: &str = "
CREATE TABLE tool_calls (
    session_id TEXT NOT NULL,
    id TEXT NOT NULL,
    tool TEXT NOT NULL,
    timestamp INTEGER NOT NULL,
    failed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, id)
);
DELETE FROM files;";

/// Adds the table of the tool calls to an older history. The positions in the
/// transcripts go, so the next update reads the calls of the days it keeps.
fn add_calls(conn: &Connection) -> Result<(), crate::util::store::Error> {
    let has = "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'tool_calls')";
    if conn.query_row(has, [], |r| r.get(0))? {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    // Another process may have added it while this one waited.
    if !tx.query_row(has, [], |r| r.get(0))? {
        tx.execute_batch(CALLS_SQL)?;
    }
    tx.commit()
}

/// Where the kept conversations are, beside the usage store.
pub fn path(paths: &Paths) -> PathBuf {
    paths.db.with_file_name(FILE_NAME)
}

fn word(speaker: Speaker) -> &'static str {
    match speaker {
        Speaker::You => "you",
        Speaker::Agent => "agent",
        Speaker::Tool => "tool",
    }
}

fn speaker(word: &str) -> Speaker {
    match word {
        "you" => Speaker::You,
        "tool" => Speaker::Tool,
        _ => Speaker::Agent,
    }
}

pub(crate) fn open(db: &Path) -> Result<Connection, String> {
    if let Some(dir) = db.parent() {
        ensure_private_dir(dir).map_err(|e| e.to_string())?;
    }
    make_db_file_private(db)?;
    let conn = Connection::open(db).map_err(|e| e.to_string())?;
    conn.busy_timeout(WRITE_WAIT).map_err(|e| e.to_string())?;
    conn.execute_batch(SCHEMA_SQL).map_err(|e| e.to_string())?;
    add_calls(&conn).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// Opens the history without a write. The table of the tool calls is missing
/// until the collector updated an older history once.
pub(crate) fn open_read_only(db: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    conn.busy_timeout(READ_WAIT).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// The name `attach` gives the history on the connection of the usage store.
pub(crate) const ATTACHED: &str = "kept";

/// Adds the history to `conn`, the usage store, so one query can read both.
/// Without it, or when it cannot be read, `conn` stays as it was.
pub(crate) fn attach(conn: &Connection, db: &Path) {
    // Attaching a missing file would create it.
    if !db.exists() || is_attached(conn) {
        return;
    }
    let path = db.to_string_lossy();
    let attached = conn.execute(&format!("ATTACH ?1 AS {ATTACHED}"), [&path]);
    let calls = format!("SELECT COUNT(*) FROM (SELECT 1 FROM {ATTACHED}.tool_calls LIMIT 1)");
    let readable = conn.query_row(&calls, [], |r| r.get::<_, i64>(0)).is_ok();
    if attached.is_ok() && !readable {
        let _ = conn.execute_batch(&format!("DETACH {ATTACHED}"));
    }
}

pub(crate) fn is_attached(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name = ?1)",
        [ATTACHED],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// What was kept of session `id`, `None` when nothing was.
pub fn read(db: &Path, id: &str) -> Option<Conversation> {
    let conn = open_read_only(db).ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT agent, timestamp, speaker, text FROM entries
             WHERE session_id = ?1 ORDER BY timestamp, id",
        )
        .ok()?;
    let rows = stmt
        .query_map([id], |r| {
            let entry = Entry {
                at: r.get(1)?,
                speaker: speaker(&r.get::<_, String>(2)?),
                text: r.get(3)?,
                image: None,
            };
            Ok((r.get::<_, String>(0)?, entry))
        })
        .ok()?;
    let rows: Vec<(String, Entry)> = rows.collect::<Result<_, _>>().ok()?;
    let agent = rows.first()?.0.clone();
    let entries = rows.into_iter().map(|(_, entry)| entry).collect();
    Some(Conversation { agent, entries })
}

/// Destructive: brings the history up to `now` and removes what is older than
/// `days`. With 0 days everything that was kept goes.
pub fn update(paths: &Paths, days: u64, now: i64) -> Result<(), String> {
    let db = path(paths);
    if days == 0 && !db.exists() {
        return Ok(());
    }
    let conn = open(&db)?;
    let kept = i64::try_from(days).unwrap_or(i64::MAX);
    let since = now.saturating_sub(kept.saturating_mul(SECONDS_PER_DAY));
    if days > 0 {
        for harness in registry() {
            for (session, file) in harness.conversation_files(paths) {
                if !modified_before(&file, since) {
                    add(&conn, &*harness, &session, &file, since)?;
                }
            }
        }
    }
    let removed = conn
        .execute(
            "DELETE FROM entries WHERE timestamp < ?1 OR ?2 = 0",
            (since, kept),
        )
        .map_err(|e| e.to_string())?;
    let removed = removed
        + conn
            .execute(
                "DELETE FROM tool_calls WHERE timestamp < ?1 OR ?2 = 0",
                (since, kept),
            )
            .map_err(|e| e.to_string())?
        + conn
            .execute(
                "DELETE FROM insights WHERE last_message < ?1 OR ?2 = 0",
                (since, kept),
            )
            .map_err(|e| e.to_string())?;
    if days > 0 {
        return forget_missing(&conn);
    }
    // The positions go too, so turning it on again reads from the start.
    let forgotten = conn
        .execute("DELETE FROM files", [])
        .map_err(|e| e.to_string())?;
    if removed + forgotten > 0 {
        conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Drops the position in each transcript that is gone.
fn forget_missing(conn: &Connection) -> Result<(), String> {
    let mut stmt = conn
        .prepare("SELECT path FROM files")
        .map_err(|e| e.to_string())?;
    let names: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .and_then(|rows| rows.collect())
        .map_err(|e| e.to_string())?;
    for name in names.iter().filter(|name| !Path::new(name).exists()) {
        conn.execute("DELETE FROM files WHERE path = ?1", [name])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Adds the lines of `file` past the last one read.
fn add(
    conn: &Connection,
    harness: &dyn Harness,
    session: &str,
    file: &Path,
    since: i64,
) -> Result<(), String> {
    let err = |e: crate::util::store::Error| e.to_string();
    let name = file.to_string_lossy();
    let Ok(size) = std::fs::metadata(file).map(|m| m.len()) else {
        return Ok(());
    };
    let (read_to, read_since): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(MAX(read_to), 0), COALESCE(MAX(since), 0) FROM files WHERE path = ?1",
            [&name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(err)?;
    let known = read_to.unsigned_abs();
    // A shorter file was written again. More days to keep than when it was
    // read means it holds lines that were left out.
    let again = known > size || since < read_since;
    if known == size && !again {
        return Ok(());
    }
    let from = if again { 0 } else { known };
    let since_kept = if from == 0 { since } else { read_since };
    let Ok(mut source) = std::fs::File::open(file) else {
        return Ok(());
    };
    if source.seek(SeekFrom::Start(from)).is_err() {
        return Ok(());
    }
    let mut said = Vec::new();
    let mut calls = Vec::new();
    let read = read_lines_in(&mut BufReader::new(source), &mut |line| {
        said.extend(harness.said(line));
        calls.extend(harness.tool_calls(line));
    });
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(err)?;
    {
        let mut insert = tx
            .prepare(
                "INSERT OR IGNORE INTO entries (session_id, key, agent, timestamp, speaker, text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(err)?;
        for (key, e) in said.iter().filter(|(_, e)| e.at >= since) {
            insert
                .execute((
                    session,
                    key,
                    harness.speaker(),
                    e.at,
                    word(e.speaker),
                    &e.text,
                ))
                .map_err(err)?;
        }
    }
    keep_calls(&tx, session, &calls, since).map_err(err)?;
    tx.execute(
        "INSERT OR REPLACE INTO files (path, read_to, since) VALUES (?1, ?2, ?3)",
        (
            &name,
            i64::try_from(from + read).unwrap_or(i64::MAX),
            since_kept,
        ),
    )
    .map_err(err)?;
    tx.commit().map_err(err)
}

fn keep_calls(
    tx: &Transaction<'_>,
    session: &str,
    calls: &[ToolCall],
    since: i64,
) -> Result<(), crate::util::store::Error> {
    let mut made = tx.prepare(
        "INSERT OR IGNORE INTO tool_calls (session_id, id, tool, timestamp) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut failed =
        tx.prepare("UPDATE tool_calls SET failed = 1 WHERE session_id = ?1 AND id = ?2")?;
    for call in calls {
        match call {
            ToolCall::Made { id, tool, at } if *at >= since => {
                made.execute((session, id, tool, at))?;
            }
            ToolCall::Made { .. } => {}
            ToolCall::Failed { id } => {
                failed.execute((session, id))?;
            }
        }
    }
    Ok(())
}

/// Runs [`update`] once a minute on a thread of its own, one at a time, for a
/// loop that must not wait on it.
#[derive(Default)]
pub struct Keeper {
    running: Option<JoinHandle<()>>,
    last: Option<Instant>,
}

impl Keeper {
    pub fn tick(&mut self, paths: &Paths) {
        if self.running.as_ref().is_some_and(|r| !r.is_finished())
            || self.last.is_some_and(|last| last.elapsed() < EVERY)
        {
            return;
        }
        self.last = Some(Instant::now());
        let paths = paths.clone();
        self.running = Some(std::thread::spawn(move || {
            let days = crate::config::history_days(&paths.home);
            // The usage figures do not need the history, so a failure waits for
            // the next pass.
            let _ = update(&paths, days, crate::util::time::now_secs());
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 2026-09-03T01:00:00Z.
    const NOW: i64 = 1_788_397_200;

    fn line(uuid: &str, time: &str, text: &str) -> String {
        format!(
            r#"{{"type":"user","uuid":"{uuid}","timestamp":"{time}","message":{{"content":"{text}"}}}}"#
        ) + "\n"
    }

    fn texts(paths: &Paths) -> Vec<String> {
        let kept = read(&path(paths), "abc");
        kept.map_or(Vec::new(), |c| {
            c.entries.into_iter().map(|e| e.text).collect()
        })
    }

    #[test]
    fn a_conversation_stays_after_its_transcript_and_goes_after_its_days() {
        // Arrange
        let home = crate::util::scratch_dir("history");
        let paths = Paths::from_home(&home);
        let project = paths.claude_projects.join("-work");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("abc.jsonl");
        let old = line("0", "2026-07-01T00:00:00.000Z", "too old");
        let first = line("1", "2026-09-02T00:00:00.000Z", "one");
        std::fs::write(&file, old + &first + "{\"half").unwrap();
        let add_line = |text: &str| {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            f.write_all(text.as_bytes()).unwrap();
        };

        // Act
        update(&paths, 30, NOW).unwrap();
        let after_one = texts(&paths);
        update(&paths, 90, NOW).unwrap();
        let more_days = texts(&paths);
        update(&paths, 30, NOW).unwrap();
        add_line(&("\"}\n".to_string() + &line("2", "2026-09-03T00:00:00.000Z", "two")));
        update(&paths, 30, NOW).unwrap();
        let after_two = texts(&paths);
        // The agent writes the file again, shorter and with a line it had.
        std::fs::write(&file, &first).unwrap();
        update(&paths, 30, NOW).unwrap();
        std::fs::remove_file(&file).unwrap();
        update(&paths, 30, NOW).unwrap();
        let after_deletion = crate::conversation::read(&paths, "abc").unwrap();
        update(&paths, 30, NOW + 30 * SECONDS_PER_DAY - 3_600).unwrap();
        let a_month_later = texts(&paths);
        update(&paths, 0, NOW).unwrap();
        let turned_off = texts(&paths);
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path(&paths))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        let _ = std::fs::remove_dir_all(&home);

        // Assert
        assert_eq!(after_one, ["one"]);
        assert_eq!(more_days, ["too old", "one"]);
        assert_eq!(after_two, ["one", "two"]);
        assert_eq!(
            (after_deletion.agent.as_str(), after_deletion.entries.len()),
            ("Claude", 2)
        );
        assert_eq!(a_month_later, ["two"]);
        assert!(turned_off.is_empty());
        #[cfg(unix)]
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_history_that_is_off_makes_no_file() {
        let home = crate::util::scratch_dir("history-off");
        let paths = Paths::from_home(&home);

        update(&paths, 0, NOW).unwrap();

        assert!(!path(&paths).exists());
        assert_eq!(read(&path(&paths), "abc"), None);
        let _ = std::fs::remove_dir_all(&home);
    }
}
