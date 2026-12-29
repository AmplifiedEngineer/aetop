// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The names of the machines. A name leaves a machine only when its user set
//! one: the hostname is never sent.

use std::collections::HashMap;

use crate::push::record_failure;
use crate::store::{params, Connection, Error};
use crate::transport::{Statement, Transport, Value};

/// The names the other machines sent. An older database lacks the table.
const LOCAL_SQL: &str =
    "CREATE TABLE IF NOT EXISTS machine_names (machine TEXT PRIMARY KEY, name TEXT NOT NULL);";
const REMOTE_SQL: &str =
    "CREATE TABLE IF NOT EXISTS shared_machines (machine TEXT PRIMARY KEY, name TEXT NOT NULL)";
const SAVE_SQL: &str = "INSERT INTO shared_machines (machine, name) VALUES (?, ?)
     ON CONFLICT(machine) DO UPDATE SET name = excluded.name";
const FORGET_SQL: &str = "DELETE FROM shared_machines WHERE machine = ?";
const FORGET_ALL_SQL: &str = "DELETE FROM shared_machines";
const READ_SQL: &str = "SELECT machine, name FROM shared_machines";
const EXISTS_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'machine_names')";
/// The characters kept of a name.
const MAX_NAME: usize = 40;

fn statement(sql: &str, args: &[&str]) -> Statement {
    Statement {
        sql: sql.to_string(),
        args: args.iter().map(|a| Value::Text((*a).to_string())).collect(),
    }
}

/// `name` without the control characters that could move a terminal's cursor,
/// and cut to a length a header has room for.
#[must_use]
pub fn clean(name: &str) -> String {
    let shown = name.trim().chars().filter(|c| !c.is_control());
    shown.take(MAX_NAME).collect::<String>().trim().to_string()
}

/// The names the other machines sent, by machine id.
pub fn known(local: &Connection) -> Result<HashMap<String, String>, Error> {
    let stored: bool = local.query_row(EXISTS_SQL, [], |r| r.get(0))?;
    if !stored {
        return Ok(HashMap::new());
    }
    let mut names = local.prepare("SELECT machine, name FROM machine_names")?;
    let rows = names.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Sends the name of `machine`, or removes one it no longer has.
pub(crate) fn push(
    local: &Connection,
    transport: &dyn Transport,
    machine: &str,
    name: Option<&str>,
) -> Result<(), String> {
    let change = match name {
        Some(name) => statement(SAVE_SQL, &[machine, &clean(name)]),
        None => statement(FORGET_SQL, &[machine]),
    };
    transport
        .execute(&[statement(REMOTE_SQL, &[]), change])
        .map(|_| ())
        .map_err(|e| failed(local, &e))
}

/// Replaces the local copy with the names on the remote.
pub(crate) fn pull(local: &Connection, transport: &dyn Transport) -> Result<(), String> {
    let results = transport
        .execute(&[statement(REMOTE_SQL, &[]), statement(READ_SQL, &[])])
        .map_err(|e| failed(local, &e))?;
    let rows = results
        .last()
        .map(|r| r.rows.as_slice())
        .unwrap_or_default();
    keep(local, rows).map_err(|e| format!("the local database failed: {e}"))
}

fn keep(local: &Connection, rows: &[Vec<Value>]) -> Result<(), Error> {
    local.execute_batch(LOCAL_SQL)?;
    let tx = local.unchecked_transaction()?;
    tx.execute("DELETE FROM machine_names", [])?;
    for row in rows {
        if let [Value::Text(machine), Value::Text(name)] = row.as_slice() {
            let name = clean(name);
            if !name.is_empty() {
                tx.execute(
                    "INSERT OR REPLACE INTO machine_names (machine, name) VALUES (?1, ?2)",
                    params![machine, name],
                )?;
            }
        }
    }
    tx.commit()
}

/// The statements that remove the name of `machine` from the remote, or every
/// name for `None`.
pub(crate) fn purge(machine: Option<&str>) -> [Statement; 2] {
    let delete = match machine {
        Some(machine) => statement(FORGET_SQL, &[machine]),
        None => statement(FORGET_ALL_SQL, &[]),
    };
    [statement(REMOTE_SQL, &[]), delete]
}

fn failed(local: &Connection, error: &dyn std::fmt::Display) -> String {
    let _ = record_failure(local, error);
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line_without_control_characters() {
        assert_eq!(clean("  work\u{1b}[2J laptop\n"), "work[2J laptop");
        assert_eq!(clean(&"x".repeat(MAX_NAME + 5)).len(), MAX_NAME);
        assert_eq!(clean(" \t "), "");
    }
}
