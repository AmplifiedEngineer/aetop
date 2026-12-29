// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

// The fake server is shared; this file only needs the settings store.
#[path = "support/sqlite_fake.rs"]
mod sqlite_fake;
#[allow(dead_code)]
mod support;

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use aetop_sync::cli::{run, Context, EXIT_FAILED, EXIT_OK, EXIT_USAGE};
use aetop_sync::settings::Settings;
use aetop_sync::store::Connection;
use support::MemorySettings;

const NOW: i64 = 1_800_000_000;
const SENTINEL: &str = "sentinel-token-9f3a";
const URL: &str = "https://secret-db-name.turso.io/path?authToken=nope";
static NEXT: AtomicU32 = AtomicU32::new(0);

struct Outcome {
    code: u8,
    stdout: String,
    stderr: String,
}

/// A data folder owned by one test. It is emptied before use, so a folder a
/// cached `target/tmp` kept from an earlier process with the same pid never
/// leaks its `usage.db` in, and it is removed when the test ends.
struct TestDir(PathBuf);

impl std::ops::Deref for TestDir {
    type Target = std::path::Path;

    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir() -> TestDir {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "settings-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TestDir(dir)
}

fn pb(
    dir: &std::path::Path,
    store: &MemorySettings,
    args: &[&str],
    stdin: &str,
    token: Option<&str>,
) -> Outcome {
    let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    let env = |name: &str| {
        (name == "AETOP_SYNC_TOKEN")
            .then(|| token.map(str::to_string))
            .flatten()
    };
    let transports = |_: &str, _| {
        Ok(Box::new(sqlite_fake::SqliteFake::new()) as Box<dyn aetop_sync::transport::Transport>)
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut input = Cursor::new(stdin.as_bytes().to_vec());
    let mut ctx = Context {
        data_dir: dir.to_path_buf(),
        settings: store,
        transports: &transports,
        env: &env,
        now: &|| NOW,
        input: &mut input,
        out: &mut out,
        err: &mut err,
    };
    let code = run(&args, &mut ctx);
    Outcome {
        code,
        stdout: String::from_utf8(out).unwrap(),
        stderr: String::from_utf8(err).unwrap(),
    }
}

fn enable_yes(dir: &std::path::Path, store: &MemorySettings, accounts: &[&str]) -> Outcome {
    let mut args = vec!["enable", "--remote", URL, "--yes"];
    for account in accounts {
        args.extend(["--account", account]);
    }
    pb(dir, store, &args, "", None)
}

#[test]
fn a_fresh_store_has_everything_off() {
    // Arrange
    let store = MemorySettings::new();

    // Act
    let settings = store.get();

    // Assert
    assert_eq!(settings, Settings::default());
    assert_eq!(settings.remote, None);
}

#[test]
fn enable_without_a_remote_fails_with_the_fix() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = pb(&dir, &store, &["enable", "--yes"], "", None);

    // Assert
    assert_eq!(outcome.code, EXIT_USAGE);
    assert!(
        outcome.stderr.contains("aetop sync enable --remote"),
        "{}",
        outcome.stderr
    );
}

#[test]
fn unknown_flags_are_errors_and_help_works() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let unknown = pb(&dir, &store, &["status", "--bogus"], "", None);
    let helps: Vec<Outcome> = ["enable", "disable", "status"]
        .iter()
        .map(|c| pb(&dir, &store, &[c, "--help"], "", None))
        .collect();

    // Assert
    assert_eq!(unknown.code, EXIT_USAGE);
    assert!(helps
        .iter()
        .all(|h| h.code == EXIT_OK && h.stdout.contains("usage: aetop sync")));
}

#[test]
fn answering_no_leaves_sync_off_and_saves_nothing() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = pb(
        &dir,
        &store,
        &["enable", "--remote", URL, "--account", "a"],
        "no\n",
        None,
    );

    // Assert
    assert_eq!(outcome.code, EXIT_FAILED);
    assert!(outcome
        .stdout
        .contains("Nothing leaves this machine until you answer yes"));
    assert_eq!(store.saves(), 0);
}

#[test]
fn the_consent_text_lists_what_leaves_and_what_does_not() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = pb(
        &dir,
        &store,
        &["enable", "--remote", URL, "--account", "a@x.io"],
        "no\n",
        None,
    );

    // Assert
    for expected in [
        "secret-db-name.turso.io",
        "event_id, timestamp, account, repo, model",
        "salted 128-bit hashes",
        "Never sent: session id, branch, path or raw email",
        "Accounts that will sync: a@x.io",
    ] {
        assert!(
            outcome.stdout.contains(expected),
            "{expected}: {}",
            outcome.stdout
        );
    }
    assert!(!outcome.stdout.contains("authToken"));
}

#[test]
fn yes_sets_the_remote_and_the_accounts_and_never_shows_the_token() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = pb(
        &dir,
        &store,
        &["enable", "--remote", URL, "--account", "a"],
        "yes\n",
        Some(SENTINEL),
    );

    // Assert
    assert_eq!(outcome.code, EXIT_OK, "{}", outcome.stderr);
    let settings = store.get();
    assert_eq!(settings.remote.as_deref(), Some(URL));
    assert_eq!(settings.accounts, ["a"]);
    for seen in [&outcome.stdout, &outcome.stderr, &format!("{settings:?}")] {
        assert!(!seen.contains(SENTINEL));
    }
}

#[test]
fn enabling_with_no_account_syncs_nothing_and_says_so() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = enable_yes(&dir, &store, &[]);

    // Assert
    assert_eq!(outcome.code, EXIT_OK);
    assert!(outcome.stdout.contains("Nothing will sync until"));
    assert!(store.get().remote.is_some());
}

#[test]
fn bad_urls_are_rejected_before_anything_is_asked_or_saved() {
    for url in ["ftp://db.example.com", "http://db.example.com", "no-scheme"] {
        // Arrange
        let (dir, store) = (temp_dir(), MemorySettings::new());

        // Act
        let outcome = pb(
            &dir,
            &store,
            &["enable", "--remote", url, "--yes"],
            "",
            None,
        );

        // Assert
        assert_eq!(outcome.code, EXIT_USAGE, "{url}");
        assert_eq!(store.saves(), 0, "{url}");
    }
}

#[test]
fn plain_http_to_localhost_is_accepted() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = pb(
        &dir,
        &store,
        &["enable", "--remote", "http://127.0.0.1:8080", "--yes"],
        "",
        None,
    );

    // Assert
    assert_eq!(outcome.code, EXIT_OK, "{}", outcome.stderr);
}

#[test]
fn settings_that_cannot_be_read_are_a_named_error_and_nothing_is_saved() {
    // Arrange
    let dir = temp_dir();
    let store = MemorySettings::unreadable("config.json is not valid");

    // Act
    let outcomes: Vec<Outcome> = [
        vec!["status"],
        vec!["disable"],
        vec!["enable", "--remote", URL, "--yes"],
    ]
    .iter()
    .map(|args| pb(&dir, &store, args, "", None))
    .collect();

    // Assert
    for outcome in &outcomes {
        assert_eq!(outcome.code, EXIT_FAILED);
        assert!(
            outcome.stderr.contains("config.json is not valid"),
            "{}",
            outcome.stderr
        );
    }
    assert_eq!(store.saves(), 0);
}

#[test]
fn disable_keeps_the_allowlist_and_is_idempotent() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());
    enable_yes(&dir, &store, &["a", "b"]);

    // Act
    let first = pb(&dir, &store, &["disable"], "", None);
    let second = pb(&dir, &store, &["disable"], "", None);

    // Assert
    assert_eq!((first.code, second.code), (EXIT_OK, EXIT_OK));
    let settings = store.get();
    assert_eq!(settings.remote.as_deref(), Some(URL));
    assert!(!settings.enabled);
    assert_eq!(settings.accounts, ["a", "b"]);
}

#[test]
fn disable_on_a_fresh_store_saves_nothing() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    let outcome = pb(&dir, &store, &["disable"], "", None);

    // Assert
    assert_eq!(outcome.code, EXIT_OK);
    assert_eq!(store.saves(), 0);
}

#[test]
fn changing_the_allowlist_sets_reset_watermark_and_the_same_list_does_not() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());

    // Act
    enable_yes(&dir, &store, &[]);
    let empty = store.get().reset_watermark;
    enable_yes(&dir, &store, &["a"]);
    let added = store.get().reset_watermark;
    let mut settings = store.get();
    settings.reset_watermark = false;
    store.set(settings);
    enable_yes(&dir, &store, &["a"]);
    let same = store.get().reset_watermark;

    // Assert
    assert!(!empty);
    assert!(added);
    assert!(!same);
}

#[test]
fn status_prints_each_state_without_the_token() {
    // Arrange
    let (off, off_store) = (temp_dir(), MemorySettings::new());
    let (unset, unset_store) = (temp_dir(), MemorySettings::new());
    enable_yes(&unset, &unset_store, &["a", "b"]);

    // Act
    let off_out = pb(&off, &off_store, &["status"], "", Some(SENTINEL));
    let unset_out = pb(&unset, &unset_store, &["status"], "", None);
    let set_out = pb(&unset, &unset_store, &["status"], "", Some(SENTINEL));

    // Assert
    assert!(off_out.stdout.contains("sync: off"));
    assert!(off_out.stdout.contains("remote host: none"));
    assert!(unset_out.stdout.contains("sync: on"));
    assert!(unset_out
        .stdout
        .contains("remote host: secret-db-name.turso.io\n"));
    assert!(unset_out.stdout.contains("accounts (2): a, b"));
    assert!(unset_out.stdout.contains("token: unset"));
    assert!(set_out.stdout.contains("token: set"));
    assert!(unset_out.stdout.contains("rows pending: not started"));
    for outcome in [&off_out, &unset_out, &set_out] {
        assert_eq!(outcome.code, EXIT_OK);
        assert!(!outcome.stdout.contains(SENTINEL) && !outcome.stderr.contains(SENTINEL));
        assert!(!outcome.stdout.contains("authToken") && !outcome.stdout.contains("/path"));
    }
}

#[test]
fn status_reads_the_local_sync_state_and_counts_pending_rows() {
    // Arrange
    let (dir, store) = (temp_dir(), MemorySettings::new());
    enable_yes(&dir, &store, &["dev@example.com"]);
    let db = Connection::open(dir.join("usage.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE usage_events (event_id TEXT PRIMARY KEY, account TEXT NOT NULL);
         CREATE TABLE sync_watermarks (table_name TEXT PRIMARY KEY, rowid_mark INTEGER NOT NULL);
         CREATE TABLE sync_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO usage_events VALUES ('1', 'dev@example.com'), ('2', 'dev@example.com'),
            ('3', 'dev@example.com'), ('4', 'other@example.com');
         INSERT INTO sync_watermarks VALUES ('usage_events', 1);
         INSERT INTO sync_state VALUES ('last_success', '1799999000'), ('failures', '2');",
    )
    .unwrap();
    drop(db);
    let mut settings = store.get();
    assert!(settings.reset_watermark);
    let before_reset_consumed = pb(&dir, &store, &["status"], "", None);
    settings.reset_watermark = false;
    store.set(settings);

    // Act
    let outcome = pb(&dir, &store, &["status"], "", None);

    // Assert
    assert_eq!(outcome.code, EXIT_OK, "{}", outcome.stderr);
    assert!(outcome.stdout.contains("last success: 16 minutes ago"));
    assert!(outcome.stdout.contains("last error: not started"));
    assert!(outcome.stdout.contains("failures: 2"));
    assert!(
        outcome.stdout.contains("rows pending: 2"),
        "{}",
        outcome.stdout
    );
    assert!(outcome.stdout.contains("schema: not started"));
    assert!(before_reset_consumed.stdout.contains("rows pending: 3"));
}
