// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

#[path = "support/harness.rs"]
mod harness;
#[path = "support/local.rs"]
mod local;
#[path = "support/sqlite_fake.rs"]
mod sqlite_fake;
#[allow(dead_code)]
mod support;

use aetop_sync::cli::{EXIT_FAILED, EXIT_OK, EXIT_USAGE};
use aetop_sync::local_schema::{MAX_USAGE_DB_SCHEMA_VERSION, MIN_USAGE_DB_SCHEMA_VERSION};
use aetop_sync::names;
use aetop_sync::push::backoff_seconds;
use aetop_sync::settings::Settings;
use aetop_sync::sync_cmd::{last_run, LastRun};
use harness::{Machine, Remote, NOW, SENTINEL, TOKEN_ENV};
use local::ACCOUNT;

const OTHER_ACCOUNT: &str = "other@example.com";
const NETWORK_COMMANDS: [&str; 3] = ["push", "pull", "run"];
const SHARED_ROWS: &str = "SELECT COUNT(*) FROM shared_usage_events";

fn machine_with_rows(test: &str, id: &str, rows: usize) -> Machine {
    let machine = Machine::new(test, id);
    let db = machine.db();
    for n in 0..rows {
        local::insert_for(&db, &format!("{id}-e{n}"), NOW - 10_000, 10, ACCOUNT, id);
    }
    local::insert_for(
        &db,
        &format!("{id}-other"),
        NOW - 10_000,
        10,
        OTHER_ACCOUNT,
        id,
    );
    machine
}

fn count(machine: &Machine, sql: &str) -> i64 {
    machine.db().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn network_commands_with_no_remote_say_sync_is_off_and_build_no_transport() {
    for command in NETWORK_COMMANDS {
        // Arrange
        let remote = Remote::start();
        let never = machine_with_rows("off-never", "m1", 1);
        let disabled = machine_with_rows("off-disabled", "m2", 1);
        disabled.enable(&remote.url, &[ACCOUNT]);
        assert_eq!(disabled.pb(&["disable"]).code, EXIT_OK);
        // Act
        let outcomes = [never.pb(&[command]), disabled.pb(&[command])];
        // Assert
        for outcome in outcomes {
            assert_eq!(outcome.code, EXIT_OK, "{command}: {}", outcome.stderr);
            assert_eq!(outcome.stdout.lines().count(), 1, "{command}");
            assert!(outcome.stdout.contains("sync is off"), "{command}");
            assert_eq!(outcome.stderr, "", "{command}");
        }
        assert_eq!(never.transports_built() + disabled.transports_built(), 0);
        assert_eq!(remote.requests(), 0);
    }
}

#[test]
fn an_unset_token_is_a_named_error_without_a_request() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("no-token", "m1", 1);
    machine.enable(&remote.url, &[ACCOUNT]);
    // Act
    let outcome = machine.pb_at(&["push"], NOW, "", None);
    // Assert
    assert_eq!(outcome.code, EXIT_FAILED);
    assert!(outcome.stderr.contains("AETOP_SYNC_TOKEN"));
    assert_eq!(remote.requests(), 0);
}

#[test]
fn push_sends_only_allowlisted_accounts_and_prints_a_one_line_summary() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("push-allow", "m1", 2);
    machine.enable(&remote.url, &[ACCOUNT]);
    // Act
    let outcome = machine.pb(&["push"]);
    // Assert
    assert_eq!(outcome.code, EXIT_OK, "{}", outcome.stderr);
    assert_eq!(outcome.stdout, "pushed 2 rows, pulled 0 rows, 0 overlaps\n");
    assert_eq!(remote.count(SHARED_ROWS), 2);
    assert_eq!(
        remote.count("SELECT COUNT(*) FROM shared_meta WHERE key = 'salt'"),
        1
    );
    assert!(!outcome.stdout.contains(&remote.url));
}

#[test]
fn reset_watermark_re_sends_every_row_and_is_cleared_only_after_success() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("reset", "m1", 2);
    machine.enable(&remote.url, &[ACCOUNT]);
    assert_eq!(machine.pb(&["push"]).code, EXIT_OK);
    let mut settings = machine.settings();
    settings.reset_watermark = true;
    machine.set_settings(settings);
    remote.refuse_requests_containing("INSERT INTO shared_usage_events");
    // Act
    let failed = machine.pb(&["push"]);
    // Assert
    assert_eq!(failed.code, EXIT_FAILED);
    assert!(machine.settings().reset_watermark);
    // Arrange
    remote.refuse_requests_containing("never matches this text");
    // Act
    let retried = machine.pb_at(&["push", "--force"], NOW + 1, "", Some(SENTINEL));
    // Assert
    assert_eq!(retried.code, EXIT_OK, "{}", retried.stderr);
    assert!(retried.stdout.starts_with("pushed 2 rows"));
    assert!(!machine.settings().reset_watermark);
}

#[test]
fn clearing_the_reset_after_a_push_writes_no_other_setting() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("reset-narrow", "m1", 2);
    machine.enable(&remote.url, &[ACCOUNT]);
    let mut settings = machine.settings();
    settings.reset_watermark = true;
    machine.set_settings(settings);
    let saves_before = machine.saves();
    // Act
    let pushed = machine.pb(&["push"]);
    // Assert
    assert_eq!(pushed.code, EXIT_OK, "{}", pushed.stderr);
    assert!(!machine.settings().reset_watermark);
    assert_eq!(machine.saves(), saves_before);
}

#[test]
fn two_machines_converge_through_one_remote() {
    // Arrange
    let remote = Remote::start();
    let a = machine_with_rows("two-a", "machine-a", 2);
    let b = machine_with_rows("two-b", "machine-b", 1);
    a.enable(&remote.url, &[ACCOUNT]);
    b.enable(&remote.url, &[ACCOUNT]);
    // Act
    let a_first = a.pb(&["run"]);
    let b_sync = b.pb(&["run"]);
    let a_second = a.pb(&["pull"]);
    // Assert
    assert_eq!(a_first.stdout, "pushed 2 rows, pulled 0 rows, 0 overlaps\n");
    assert_eq!(b_sync.stdout, "pushed 1 rows, pulled 2 rows, 0 overlaps\n");
    assert_eq!(
        a_second.stdout,
        "pushed 0 rows, pulled 1 rows, 0 overlaps\n"
    );
    let copies = "SELECT COUNT(*) FROM usage_events_remote WHERE machine = ";
    assert_eq!(count(&b, &format!("{copies}'machine-a'")), 2);
    assert_eq!(count(&a, &format!("{copies}'machine-b'")), 1);
    assert_eq!(remote.count(SHARED_ROWS), 3);
}

#[test]
fn a_salt_that_differs_from_the_remote_stops_with_the_purge_message() {
    // Arrange
    let remote = Remote::start();
    let a = machine_with_rows("salt-a", "machine-a", 1);
    let b = machine_with_rows("salt-b", "machine-b", 1);
    a.enable(&remote.url, &[ACCOUNT]);
    b.enable(&remote.url, &[ACCOUNT]);
    assert_eq!(a.pb(&["push"]).code, EXIT_OK);
    b.db()
        .execute("INSERT INTO sync_state VALUES ('salt', 'an-old-salt')", [])
        .unwrap();
    // Act
    let outcome = b.pb(&["run"]);
    // Assert
    assert_eq!(outcome.code, EXIT_FAILED);
    assert!(outcome.stderr.contains("aetop sync purge"));
    assert_eq!(remote.count(SHARED_ROWS), 1);
}

#[test]
fn failures_back_off_until_the_wait_passes_unless_forced() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("backoff", "m1", 1);
    machine.enable(&remote.url, &[ACCOUNT]);
    let wait = i64::try_from(backoff_seconds(2)).unwrap();
    machine
        .db()
        .execute_batch(&format!(
            "INSERT INTO sync_state VALUES ('failures', '2'), ('last_attempt', '{NOW}')"
        ))
        .unwrap();
    // Act
    let early = machine.pb_at(&["push"], NOW + wait - 1, "", Some(SENTINEL));
    let requests_when_skipped = remote.requests();
    let forced = machine.pb_at(&["push", "--force"], NOW + 1, "", Some(SENTINEL));
    let after = machine.pb_at(&["pull"], NOW + wait + 5, "", Some(SENTINEL));
    // Assert
    assert_eq!(early.code, EXIT_OK);
    assert!(early.stdout.contains("backing off"));
    assert_eq!(requests_when_skipped, 0);
    assert_eq!(forced.code, EXIT_OK, "{}", forced.stderr);
    assert_eq!(after.code, EXIT_OK);
    assert!(after.stdout.starts_with("pushed"));
}

#[test]
fn a_usage_db_newer_or_older_than_sync_understands_makes_no_remote_request() {
    for command in NETWORK_COMMANDS {
        for (version, expected) in [
            (MAX_USAGE_DB_SCHEMA_VERSION + 1, "update aetop"),
            (MIN_USAGE_DB_SCHEMA_VERSION - 1, "run any aetop command"),
        ] {
            // Arrange
            let remote = Remote::start();
            let machine = machine_with_rows("version", "m1", 1);
            machine.enable(&remote.url, &[ACCOUNT]);
            local::stamp(&machine.db(), version);
            // Act
            let outcome = machine.pb(&[command]);
            // Assert
            assert_eq!(outcome.code, EXIT_FAILED);
            assert!(outcome.stderr.contains(expected), "{}", outcome.stderr);
            assert_eq!(remote.requests(), 0);
        }
    }
}

#[test]
fn a_missing_machine_id_or_usage_db_is_a_named_error() {
    // Arrange
    let remote = Remote::start();
    let no_id = machine_with_rows("no-id", "m1", 1);
    no_id.enable(&remote.url, &[ACCOUNT]);
    no_id.db().execute("DELETE FROM machine", []).unwrap();
    let no_db = Machine::new("no-db", "m2");
    no_db.enable(&remote.url, &[ACCOUNT]);
    std::fs::remove_file(no_db.dir.join("usage.db")).unwrap();
    // Act
    let (without_id, without_db) = (no_id.pb(&["push"]), no_db.pb(&["push"]));
    // Assert
    assert!(without_id.stderr.contains("no machine id"));
    assert!(without_db.stderr.contains("usage.db does not exist"));
    assert_eq!(remote.requests(), 0);
}

#[test]
fn every_command_has_help_and_rejects_unknown_flags() {
    // Arrange
    let machine = Machine::new("help", "m1");
    for command in ["push", "pull", "run", "purge"] {
        // Act
        let help = machine.pb(&[command, "--help"]);
        let unknown = machine.pb(&[command, "--bogus"]);
        // Assert
        assert_eq!(help.code, EXIT_OK);
        assert!(help
            .stdout
            .contains(&format!("usage: aetop sync {command}")));
        assert_eq!(unknown.code, EXIT_USAGE);
    }
}

#[test]
fn run_pushes_then_pulls() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("run-verb", "m1", 2);
    machine.enable(&remote.url, &[ACCOUNT]);

    // Act
    let outcome = machine.pb(&["run"]);

    // Assert
    assert_eq!(outcome.code, EXIT_OK, "{}", outcome.stderr);
    assert_eq!(remote.count(SHARED_ROWS), 2);
}

fn names_seen_by(machine: &Machine) -> Vec<(String, String)> {
    let mut names: Vec<_> = names::known(&machine.db()).unwrap().into_iter().collect();
    names.sort();
    names
}

fn set_name(machine: &Machine, name: Option<&str>) {
    machine.set_settings(Settings {
        name: name.map(str::to_string),
        ..machine.settings()
    });
}

#[test]
fn a_name_reaches_the_other_machine_until_its_owner_removes_or_purges_it() {
    // Arrange
    let remote = Remote::start();
    let a = machine_with_rows("name-a", "machine-a", 1);
    let b = machine_with_rows("name-b", "machine-b", 1);
    a.enable(&remote.url, &[ACCOUNT]);
    b.enable(&remote.url, &[ACCOUNT]);
    set_name(&a, Some("work\u{1b} laptop"));
    let round = || {
        a.pb(&["push"]);
        b.pb(&["pull"]);
        names_seen_by(&b)
    };
    // Act
    let named = round();
    set_name(&a, None);
    let removed = round();
    set_name(&a, Some("again"));
    let renamed = round();
    let purged = a.pb(&["purge"]);
    b.pb(&["pull"]);
    // Assert
    let entry = |name: &str| vec![("machine-a".to_string(), name.to_string())];
    assert_eq!(named, entry("work laptop"));
    assert_eq!(removed, []);
    assert_eq!(renamed, entry("again"));
    assert_eq!(purged.code, EXIT_OK, "{}", purged.stderr);
    assert_eq!(names_seen_by(&b), []);
}

#[test]
fn no_name_leaves_a_machine_that_has_a_local_name_only() {
    let remote = Remote::start();
    let machine = machine_with_rows("name-private", "machine-a", 1);
    machine.enable(&remote.url, &[ACCOUNT]);
    let rename = "UPDATE machine SET name = 'private'";
    machine.db().execute(rename, []).unwrap();

    assert_eq!(machine.pb(&["run"]).code, EXIT_OK);

    assert_eq!(remote.count("SELECT COUNT(*) FROM shared_machines"), 0);
}

#[test]
fn the_last_run_keeps_a_failure_that_never_reached_the_remote_until_a_run_works() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("last-run", "machine-a", 1);
    machine.enable(&remote.url, &[ACCOUNT]);
    let read = || last_run(&machine.db()).unwrap();
    // Act
    let before = read();
    machine.pb_at(&["run"], NOW, "", None);
    let without_token = read();
    machine.pb(&["run"]);
    let worked = read();
    // Assert
    assert_eq!(before, LastRun::default());
    assert_eq!(without_token.success, None);
    assert!(without_token.problem.unwrap().contains(TOKEN_ENV));
    assert_eq!((worked.success, worked.problem), (Some(NOW), None));
}

#[test]
fn enable_saves_nothing_when_the_database_refuses_and_test_says_why() {
    // Arrange
    let remote = Remote::start();
    let machine = machine_with_rows("enable-check", "machine-a", 1);
    let enable = ["enable", "--remote", &remote.url, "--name", "desk", "--yes"];
    // Act
    remote.refuse_everything();
    let refused = machine.pb(&enable);
    let settings_after_refusal = machine.settings();
    remote.accept_again();
    let accepted = machine.pb(&enable);
    let tested = machine.pb(&["test"]);
    remote.refuse_everything();
    let test_refused = machine.pb(&["test"]);
    // Assert
    assert_eq!(refused.code, EXIT_FAILED);
    assert!(refused.stderr.contains("Nothing was saved"));
    assert_eq!(settings_after_refusal, Settings::default());
    assert_eq!(accepted.code, EXIT_OK, "{}", accepted.stderr);
    assert!(accepted.stdout.contains("leaves too: desk"));
    assert_eq!(machine.settings().name.as_deref(), Some("desk"));
    assert_eq!(tested.code, EXIT_OK, "{}", tested.stderr);
    assert_eq!(test_refused.code, EXIT_FAILED);
    assert_eq!(remote.query("SELECT name FROM sqlite_master").len(), 0);
}
