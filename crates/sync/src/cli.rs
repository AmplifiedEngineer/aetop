// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `aetop sync` command line. `disable` and `status` make no
//! network call, and `enable` and `test` only check the remote. The others
//! live in their own modules.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use crate::store::schema::stored_version;
use crate::store::types::Value as Sql;
use crate::store::{params_from_iter, Connection, OpenFlags, OptionalExtension};

use crate::names;
use crate::purge;
use crate::remote::{check, REMOTE_SCHEMA_VERSION};
use crate::session::{connect, TransportFactory, NO_REMOTE, USAGE_DB_FILE};
use crate::settings::{Settings, SettingsStore};
use crate::sync_cmd::{self, Kind};
use crate::tables::usage_events;
use crate::token::{resolve_token, DEFAULT_TOKEN_ENV};
use crate::transport::validate_url;

pub const EXIT_OK: u8 = 0;
pub const EXIT_FAILED: u8 = 1;
pub const EXIT_USAGE: u8 = 2;

const NOT_STARTED: &str = "not started";
const KEY_LAST_SUCCESS: &str = "last_success";
const KEY_LAST_ERROR: &str = "last_error";
const KEY_FAILURES: &str = "failures";
const TABLE_EXISTS_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)";
const READ_STATE_SQL: &str = "SELECT value FROM sync_state WHERE key = ?1";
const READ_MARK_SQL: &str = "SELECT rowid_mark FROM sync_watermarks WHERE table_name = ?1";

const TOP_USAGE: &str =
    "usage: aetop sync <enable | disable | status | test | push | pull | run | purge> [--help]";
const ENABLE_USAGE: &str =
    "usage: aetop sync enable --remote URL [--account KEY]... [--name NAME] [--token-env NAME] [--yes]\n\
  --remote URL      the Turso database URL (https or libsql)\n\
  --account KEY     a local account key to sync, repeatable; with none, nothing syncs\n\
  --name NAME       what your other machines call this one; \"\" removes it\n\
  --token-env NAME  the environment variable that holds the token (default AETOP_SYNC_TOKEN)\n\
  --yes             skip the confirmation question";
const DISABLE_USAGE: &str =
    "usage: aetop sync disable\nTurns sync off. Local data, the account list and the remote are kept.";
const STATUS_USAGE: &str =
    "usage: aetop sync status\nShows whether sync is on, and its local state. Makes no network call.";
const TEST_USAGE: &str = "usage: aetop sync test\nConnects to the database and changes nothing.";
const CONNECTED: &str = "The database answers and the token works.";
const MISSING_REMOTE: &str =
    "missing --remote: run `aetop sync enable --remote https://YOUR-DB.turso.io`";

/// Everything a command touches, injected so tests need no real home, clock or
/// network.
pub struct Context<'a> {
    /// The folder that holds `usage.db`.
    pub data_dir: PathBuf,
    pub settings: &'a dyn SettingsStore,
    /// Called only when a command talks to the remote.
    pub transports: &'a TransportFactory<'a>,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub now: &'a dyn Fn() -> i64,
    pub input: &'a mut dyn BufRead,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Context<'_> {
    pub(crate) fn say(&mut self, line: &str) {
        let _ = writeln!(self.out, "{line}");
    }

    pub(crate) fn fail(&mut self, code: u8, line: &str) -> u8 {
        let _ = writeln!(self.err, "{line}");
        code
    }
}

pub fn run(args: &[String], ctx: &mut Context) -> u8 {
    let Some((command, rest)) = args.split_first() else {
        return ctx.fail(EXIT_USAGE, TOP_USAGE);
    };
    match command.as_str() {
        "--help" | "-h" if rest.is_empty() => {
            ctx.say(TOP_USAGE);
            EXIT_OK
        }
        "enable" => enable(rest, ctx),
        "disable" => no_flags(rest, DISABLE_USAGE, ctx, disable),
        "status" => no_flags(rest, STATUS_USAGE, ctx, status),
        "test" => no_flags(rest, TEST_USAGE, ctx, test),
        "push" => sync_cmd::run(Kind::Push, rest, ctx),
        "pull" => sync_cmd::run(Kind::Pull, rest, ctx),
        "run" => sync_cmd::run(Kind::Both, rest, ctx),
        "purge" => purge::run(rest, ctx),
        other => ctx.fail(EXIT_USAGE, &format!("unknown command {other}\n{TOP_USAGE}")),
    }
}

fn no_flags(args: &[String], usage: &str, ctx: &mut Context, run: fn(&mut Context) -> u8) -> u8 {
    match args {
        [] => run(ctx),
        [flag] if flag == "--help" => {
            ctx.say(usage);
            EXIT_OK
        }
        [other, ..] => ctx.fail(EXIT_USAGE, &format!("unknown argument {other}\n{usage}")),
    }
}

struct EnableArgs {
    remote: String,
    accounts: Vec<String>,
    token_env: String,
    /// None keeps the name set before, an empty one removes it.
    name: Option<String>,
    yes: bool,
}

/// `Ok(None)` means `--help` was asked for.
fn parse_enable(args: &[String]) -> Result<Option<EnableArgs>, String> {
    let mut remote = None;
    let mut accounts: Vec<String> = Vec::new();
    let mut token_env = DEFAULT_TOKEN_ENV.to_string();
    let mut name = None;
    let mut yes = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = |flag: &str| {
            iter.next()
                .cloned()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match arg.as_str() {
            "--help" => return Ok(None),
            "--yes" => yes = true,
            "--name" => {
                let given = iter.next().ok_or("--name needs a value")?;
                name = Some(names::clean(given));
            }
            "--remote" => remote = Some(value("--remote")?),
            "--token-env" => token_env = value("--token-env")?,
            "--account" => {
                let account = value("--account")?;
                if !accounts.contains(&account) {
                    accounts.push(account);
                }
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let remote = remote.ok_or_else(|| MISSING_REMOTE.to_string())?;
    Ok(Some(EnableArgs {
        remote,
        accounts,
        token_env,
        name,
        yes,
    }))
}

fn enable(args: &[String], ctx: &mut Context) -> u8 {
    let mut args = match parse_enable(args) {
        Ok(Some(args)) => args,
        Ok(None) => {
            ctx.say(ENABLE_USAGE);
            return EXIT_OK;
        }
        Err(message) => return ctx.fail(EXIT_USAGE, &format!("{message}\n{ENABLE_USAGE}")),
    };
    if let Err(error) = validate_url(&args.remote) {
        return ctx.fail(EXIT_USAGE, &error.to_string());
    }
    let previous = match ctx.settings.load() {
        Ok(settings) => settings,
        Err(error) => return ctx.fail(EXIT_FAILED, &error.to_string()),
    };
    args.name = args.name.or(previous.name).filter(|n| !n.is_empty());
    show_consent(ctx, &args);
    if !args.yes && !confirmed(ctx) {
        ctx.say("Sync stays off.");
        return EXIT_FAILED;
    }
    if resolve_token(&args.token_env, ctx.env).is_ok() {
        if let Err(error) = try_remote(&args.remote, &args.token_env, ctx.env, ctx.transports) {
            return ctx.fail(EXIT_FAILED, &format!("{error}\nNothing was saved."));
        }
        ctx.say(CONNECTED);
    }
    let accounts_changed = sorted(&previous.accounts) != sorted(&args.accounts);
    let settings = Settings {
        remote: Some(args.remote),
        enabled: true,
        reset_watermark: previous.reset_watermark || accounts_changed,
        accounts: args.accounts,
        name: args.name,
        token_env: args.token_env,
    };
    if let Err(error) = ctx.settings.save(&settings) {
        return ctx.fail(EXIT_FAILED, &error);
    }
    ctx.say(&format!(
        "Sync is on. The database token is read from {}.",
        settings.token_env
    ));
    EXIT_OK
}

/// Connects to `remote` with the token `env` holds and changes nothing.
pub fn try_remote(
    remote: &str,
    token_env: &str,
    env: &dyn Fn(&str) -> Option<String>,
    transports: &TransportFactory<'_>,
) -> Result<(), String> {
    let transport = connect(remote, token_env, env, transports)?;
    check(&*transport).map_err(|e| format!("The database test failed: {e}"))
}

fn test(ctx: &mut Context) -> u8 {
    let tried = ctx.settings.load().and_then(|settings| {
        let remote = settings.remote.as_deref().ok_or(NO_REMOTE)?;
        try_remote(remote, &settings.token_env, ctx.env, ctx.transports)
    });
    match tried {
        Ok(()) => {
            ctx.say(CONNECTED);
            EXIT_OK
        }
        Err(error) => ctx.fail(EXIT_FAILED, &error),
    }
}

fn sorted(accounts: &[String]) -> Vec<&String> {
    let mut sorted: Vec<&String> = accounts.iter().collect();
    sorted.sort();
    sorted
}

fn show_consent(ctx: &mut Context, args: &EnableArgs) {
    let columns: Vec<&str> = usage_events().columns.iter().map(|c| c.name).collect();
    ctx.say(&format!(
        "aetop will send these usage_events columns to {}:\n  {}",
        host_of(&args.remote),
        columns.join(", ")
    ));
    ctx.say("account and repo leave as salted 128-bit hashes.");
    if let Some(name) = &args.name {
        ctx.say(&format!("The name of this machine leaves too: {name}"));
    }
    ctx.say("Never sent: session id, branch, path or raw email.");
    if args.accounts.is_empty() {
        ctx.say("Accounts that will sync: none. Nothing will sync until you run `aetop sync enable` again with --account KEY.");
    } else {
        ctx.say(&format!(
            "Accounts that will sync: {}",
            args.accounts.join(", ")
        ));
    }
    ctx.say("Nothing leaves this machine until you answer yes.");
}

fn confirmed(ctx: &mut Context) -> bool {
    let _ = write!(ctx.out, "Enable sync? Type yes to continue: ");
    let _ = ctx.out.flush();
    let mut answer = String::new();
    ctx.input.read_line(&mut answer).is_ok() && answer.trim().eq_ignore_ascii_case("yes")
}

fn disable(ctx: &mut Context) -> u8 {
    let mut settings = match ctx.settings.load() {
        Ok(settings) => settings,
        Err(error) => return ctx.fail(EXIT_FAILED, &error),
    };
    if settings.enabled {
        settings.enabled = false;
        if let Err(error) = ctx.settings.save(&settings) {
            return ctx.fail(EXIT_FAILED, &error);
        }
    }
    ctx.say("Sync is off. Local data and the account list are kept.");
    EXIT_OK
}

fn status(ctx: &mut Context) -> u8 {
    let settings = match ctx.settings.load() {
        Ok(settings) => settings,
        Err(error) => return ctx.fail(EXIT_FAILED, &error),
    };
    ctx.say(&format!(
        "sync: {}",
        if settings.active_remote().is_some() {
            "on"
        } else {
            "off"
        }
    ));
    ctx.say(&format!(
        "remote host: {}",
        settings.active_remote().map_or("none", host_of)
    ));
    ctx.say(&format!(
        "accounts ({}): {}",
        settings.accounts.len(),
        settings.accounts.join(", ")
    ));
    ctx.say(&format!(
        "name: {}",
        settings.name.as_deref().unwrap_or("none")
    ));
    let token_set = resolve_token(&settings.token_env, ctx.env).is_ok();
    ctx.say(&format!(
        "token: {} ({})",
        if token_set { "set" } else { "unset" },
        settings.token_env
    ));
    for line in local_lines(&ctx.data_dir, &settings, (ctx.now)()) {
        ctx.say(&line);
    }
    EXIT_OK
}

/// The host of a URL: no scheme, credentials, port, path or query.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    host_port.split(':').next().unwrap_or_default()
}

/// The status lines read from `usage.db`; they say `not started` when the
/// database or a table is missing.
fn local_lines(data_dir: &Path, settings: &Settings, now: i64) -> Vec<String> {
    let path = data_dir.join(USAGE_DB_FILE);
    let not_started = || {
        [
            "last success",
            "last error",
            "failures",
            "rows pending",
            "schema",
        ]
        .map(|label| format!("{label}: {NOT_STARTED}"))
        .to_vec()
    };
    if !path.exists() {
        return not_started();
    }
    match read_local(&path, settings, now) {
        Ok(lines) => lines,
        Err(reason) => vec![format!("local state: unreadable ({reason})")],
    }
}

fn read_local(path: &Path, settings: &Settings, now: i64) -> Result<Vec<String>, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let has = |table: &str| -> Result<bool, String> {
        conn.query_row(TABLE_EXISTS_SQL, [table], |r| r.get(0))
            .map_err(|e| e.to_string())
    };
    let mut lines = Vec::new();
    let state_ready = has("sync_state")?;
    for (label, key) in [
        ("last success", KEY_LAST_SUCCESS),
        ("last error", KEY_LAST_ERROR),
        ("failures", KEY_FAILURES),
    ] {
        let value = if state_ready {
            state_value(&conn, key)?
        } else {
            None
        };
        let shown = match value {
            None => NOT_STARTED.to_string(),
            Some(text) if text.is_empty() => "none".to_string(),
            Some(text) if key == KEY_LAST_SUCCESS => ago(&text, now),
            Some(text) => text,
        };
        lines.push(format!("{label}: {shown}"));
    }
    let pending = if has("usage_events")? && has("sync_watermarks")? {
        pending_rows(&conn, settings)?.to_string()
    } else {
        NOT_STARTED.to_string()
    };
    lines.push(format!("rows pending: {pending}"));
    lines.push(schema_line(&conn)?);
    Ok(lines)
}

/// A stored unix time as `12 minutes ago`. Text that is no time stays as it is.
fn ago(stored: &str, now: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let Ok(at) = stored.parse::<i64>() else {
        return stored.to_string();
    };
    let (n, unit) = match now.saturating_sub(at).max(0) {
        s if s < MINUTE => return "less than a minute ago".to_string(),
        s if s < HOUR => (s / MINUTE, "minute"),
        s if s < DAY => (s / HOUR, "hour"),
        s => (s / DAY, "day"),
    };
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural} ago")
}

fn state_value(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row(READ_STATE_SQL, [key], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())
}

/// Rows the next push would send. A pending watermark reset counts every row.
fn pending_rows(conn: &Connection, settings: &Settings) -> Result<i64, String> {
    if settings.accounts.is_empty() {
        return Ok(0);
    }
    let table = usage_events();
    let mark: i64 = if settings.reset_watermark {
        0
    } else {
        conn.query_row(READ_MARK_SQL, [table.local_table], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(0)
    };
    let marks = vec!["?"; settings.accounts.len()].join(", ");
    let sql = format!(
        "SELECT COUNT(*) FROM {} WHERE rowid > ?1 AND account IN ({marks})",
        table.local_table
    );
    let args =
        std::iter::once(Sql::Integer(mark)).chain(settings.accounts.iter().cloned().map(Sql::Text));
    conn.query_row(&sql, params_from_iter(args), |r| r.get(0))
        .map_err(|e| e.to_string())
}

/// The remote version is only known after a push, so skew shows up there as a
/// named error; here the two versions are listed side by side.
fn schema_line(conn: &Connection) -> Result<String, String> {
    let local = stored_version(conn, USAGE_DB_FILE).map_err(|e| e.to_string())?;
    Ok(match local {
        None => format!("schema: {NOT_STARTED}"),
        Some(v) => format!(
            "schema: {USAGE_DB_FILE} version {v}, sync format version {REMOTE_SCHEMA_VERSION}"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::ago;

    #[test]
    fn a_time_reads_as_its_age() {
        let now = 1_000_000;
        for (seconds, text) in [
            (5, "less than a minute ago"),
            (60, "1 minute ago"),
            (7_200, "2 hours ago"),
            (90_000, "1 day ago"),
        ] {
            assert_eq!(ago(&(now - seconds).to_string(), now), text);
        }
        assert_eq!(ago("odd", now), "odd");
    }
}
