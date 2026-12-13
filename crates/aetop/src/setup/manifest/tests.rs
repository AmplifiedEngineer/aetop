// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Every test works in a scratch home and never reads or writes a real
//! harness file.

use std::fs;
use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::util::scratch_dir;
use crate::util::time::Clock;

const CLAUDE: &str = include_str!("../../../tests/fixtures/setup/claude-settings.json");
const CODEX: &str = include_str!("../../../tests/fixtures/setup/codex-config.toml");
const SETTINGS: &str = "~/.claude/settings.json";
const NOW: i64 = 1_765_000_000;

struct Fixed;

impl Clock for Fixed {
    fn now_secs(&self) -> i64 {
        NOW
    }
}

fn scratch_home(tag: &str) -> PathBuf {
    let home = scratch_dir(tag);
    fs::create_dir_all(&home).expect("create the scratch home");
    home
}

fn put(home: &Path, rel: &str, text: &str) -> PathBuf {
    let path = home.join(rel);
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the folder");
    fs::write(&path, text).expect("write the file");
    path
}

fn open(home: &Path) -> Setup {
    Setup::open(home, Arc::new(Fixed)).expect("open the setup")
}

fn env_key(key: &str) -> Target {
    Target::new(SETTINGS, Format::Json, &["env", key])
}

fn hook_group(command: &str) -> Value {
    json!({"matcher": "", "hooks": [{"type": "command", "command": command}]})
}

fn session_start() -> Target {
    Target::new(SETTINGS, Format::Json, &["hooks", "SessionStart"])
}

fn manifest_on_disk(home: &Path) -> Value {
    let text = fs::read_to_string(Setup::manifest_path(home)).expect("read setup.json");
    serde_json::from_str(&text).expect("setup.json is JSON")
}

#[test]
fn applying_then_restoring_returns_claude_settings_byte_for_byte() {
    // Arrange
    let home = scratch_home("claude-round-trip");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);

    // Act
    setup
        .apply_value(&env_key("OTEL_LOG_TOOL_DETAILS"), &json!("1"), Owner::Aetop)
        .expect("a new key");
    setup
        .apply_value(
            &env_key("OTEL_EXPORTER_OTLP_ENDPOINT"),
            &json!("http://127.0.0.1:47328"),
            Owner::Aetop,
        )
        .expect("a replaced key");
    let edited = fs::read_to_string(&settings).expect("read");
    let lines = setup.restore_all();

    // Assert
    assert!(edited.contains("\"OTEL_LOG_TOOL_DETAILS\": \"1\""));
    assert!(edited.contains("\"http://127.0.0.1:47328\""));
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(fs::read_to_string(&settings).expect("read"), CLAUDE);
}

#[test]
fn applying_then_restoring_returns_codex_toml_with_its_comments() {
    // Arrange
    let home = scratch_home("codex-round-trip");
    let config = put(&home, ".codex/config.toml", CODEX);
    let mut setup = open(&home);
    let model = Target::new("~/.codex/config.toml", Format::Toml, &["model"]);
    let environment = Target::new(
        "~/.codex/config.toml",
        Format::Toml,
        &["otel", "environment"],
    );

    // Act
    setup
        .apply_value(&model, &json!("gpt-6"), Owner::Aetop)
        .expect("a replaced key");
    setup
        .apply_value(&environment, &json!("aetop"), Owner::Aetop)
        .expect("a new table");
    let edited = fs::read_to_string(&config).expect("read");
    let lines = setup.restore_all();

    // Assert
    assert!(edited.contains("model = \"gpt-6\"  # default model"));
    assert!(edited.contains("# Codex config, edited by hand."));
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(fs::read_to_string(&config).expect("read"), CODEX);
}

#[test]
fn json_in_another_layout_comes_back_as_an_equal_value() {
    // Arrange
    let home = scratch_home("other-layout");
    let original = r#"{"b":1,   "env":{"A":"x"},"a":[1,2]}"#;
    let settings = put(&home, ".claude/settings.json", original);
    let mut setup = open(&home);

    // Act
    setup
        .apply_value(&env_key("B"), &json!("y"), Owner::Aetop)
        .expect("apply");
    setup.restore_all();

    // Assert
    let after: Value =
        serde_json::from_str(&fs::read_to_string(&settings).expect("read")).expect("still JSON");
    let before: Value = serde_json::from_str(original).expect("JSON");
    assert_eq!(after, before);
}

#[test]
fn a_second_apply_of_the_same_key_keeps_the_first_prior() {
    // Arrange
    let home = scratch_home("second-apply");
    put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    let key = env_key("OTEL_EXPORTER_OTLP_ENDPOINT");

    // Act
    setup
        .apply_value(&key, &json!("http://127.0.0.1:1"), Owner::Aetop)
        .expect("first");
    setup
        .apply_value(&key, &json!("http://127.0.0.1:2"), Owner::Aetop)
        .expect("second");

    // Assert
    let entries = &manifest_on_disk(&home)["entries"];
    assert_eq!(entries.as_array().expect("array").len(), 1);
    assert_eq!(entries[0]["prior"], json!("http://127.0.0.1:4318"));
    assert_eq!(entries[0]["written"], json!("http://127.0.0.1:2"));
    assert_eq!(entries[0]["state"], json!("applied"));
}

#[test]
fn a_key_the_user_changed_after_setup_is_left_alone_and_named() {
    // Arrange
    let home = scratch_home("user-changed");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    setup
        .apply_value(&env_key("FOO"), &json!("from-aetop"), Owner::Aetop)
        .expect("apply");
    let changed = fs::read_to_string(&settings)
        .expect("read")
        .replace("from-aetop", "the-users-own-secret");
    fs::write(&settings, &changed).expect("the user edits the file");

    // Act
    let lines = setup.restore_all();

    // Assert
    assert_eq!(fs::read_to_string(&settings).expect("read"), changed);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("env.FOO"), "{lines:?}");
    assert!(!lines[0].contains("the-users-own-secret"), "{lines:?}");
}

#[test]
fn a_crash_after_the_pending_entry_leaves_the_file_and_restore_keeps_it() {
    // Arrange
    let home = scratch_home("crash");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);

    // Act
    let pending = setup
        .begin_value(&env_key("OTEL_LOG_TOOL_DETAILS"), &json!("1"), Owner::Aetop)
        .expect("begin");
    drop(pending);
    drop(setup);
    let after_restart = open(&home);
    let lines = after_restart.restore_all();

    // Assert
    let entries = &manifest_on_disk(&home)["entries"];
    assert_eq!(entries[0]["state"], json!("pending"));
    assert_eq!(fs::read_to_string(&settings).expect("read"), CLAUDE);
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn a_crash_after_the_write_restores_a_pending_entry_by_the_same_rule() {
    // Arrange
    let home = scratch_home("crash-after-write");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    let pending = setup
        .begin_value(&env_key("OTEL_LOG_TOOL_DETAILS"), &json!("1"), Owner::Aetop)
        .expect("begin")
        .expect("a change to make");
    fs::write(&settings, pending.new_text.as_deref().expect("new text")).expect("the write lands");
    drop(setup);

    // Act
    let lines = open(&home).restore_all();

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(fs::read_to_string(&settings).expect("read"), CLAUDE);
}

#[test]
fn a_file_that_does_not_parse_is_not_touched_and_gets_no_entry() {
    for (rel, file, format, text) in [
        (
            ".claude/settings.json",
            SETTINGS,
            Format::Json,
            "{\"env\": ",
        ),
        (".claude/settings.json", SETTINGS, Format::Json, "[1]"),
        (
            ".codex/config.toml",
            "~/.codex/config.toml",
            Format::Toml,
            "a = \n[x",
        ),
    ] {
        // Arrange
        let home = scratch_home("malformed");
        let path = put(&home, rel, text);
        let mut setup = open(&home);

        // Act
        let result = setup.apply_value(
            &Target::new(file, format, &["k"]),
            &json!("v"),
            Owner::Aetop,
        );

        // Assert
        let message = result.expect_err("a stop");
        assert!(
            message.contains(file) && message.contains("untouched"),
            "{message}"
        );
        assert_eq!(fs::read_to_string(&path).expect("read"), text);
        assert!(setup.manifest().entries.is_empty());
        assert!(!Setup::manifest_path(&home).exists());
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_file_is_not_written_and_its_entry_stays_pending() {
    use std::os::unix::fs::PermissionsExt;

    // Arrange
    let home = scratch_home("read-only");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o444)).expect("lock the file");
    let mut setup = open(&home);

    // Act
    let result = setup.apply_value(&env_key("FOO"), &json!("x"), Owner::Aetop);

    // Assert
    let message = result.expect_err("reported");
    assert!(
        message.contains(SETTINGS) && message.contains("read-only"),
        "{message}"
    );
    assert_eq!(fs::read_to_string(&settings).expect("read"), CLAUDE);
    assert_eq!(
        manifest_on_disk(&home)["entries"][0]["state"],
        json!("pending")
    );
}

#[test]
fn restoring_removes_only_our_hook_and_keeps_the_users_in_order() {
    // Arrange
    let home = scratch_home("array-order");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    let ours = "aetop hook stop";
    let stop = Target::new(SETTINGS, Format::Json, &["hooks", "Stop"]);
    setup
        .apply_array_element(&stop, ours, &hook_group(ours), Owner::Aetop)
        .expect("apply");
    let mut doc: Value =
        serde_json::from_str(&fs::read_to_string(&settings).expect("read")).expect("JSON");
    let groups = doc["hooks"]["Stop"].as_array_mut().expect("array");
    groups.insert(0, hook_group("before"));
    groups.push(hook_group("after"));
    fs::write(
        &settings,
        serde_json::to_string_pretty(&doc).expect("render") + "\n",
    )
    .expect("the user adds hooks");

    // Act
    let lines = setup.restore_all();

    // Assert
    let after: Value =
        serde_json::from_str(&fs::read_to_string(&settings).expect("read")).expect("JSON");
    let commands: Vec<_> = after["hooks"]["Stop"]
        .as_array()
        .expect("array")
        .iter()
        .map(|g| {
            g["hooks"][0]["command"]
                .as_str()
                .expect("command")
                .to_string()
        })
        .collect();
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(commands, ["before", "notify-send done", "after"]);
}

#[test]
fn a_second_apply_of_the_same_array_element_adds_nothing() {
    // Arrange
    let home = scratch_home("array-twice");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    let command = "aetop hook start";

    // Act
    for _ in 0..2 {
        setup
            .apply_array_element(
                &session_start(),
                command,
                &hook_group(command),
                Owner::Aetop,
            )
            .expect("apply");
    }

    // Assert
    let after: Value =
        serde_json::from_str(&fs::read_to_string(&settings).expect("read")).expect("JSON");
    assert_eq!(
        after["hooks"]["SessionStart"]
            .as_array()
            .expect("array")
            .len(),
        1
    );
    assert_eq!(setup.manifest().entries.len(), 1);
}

#[test]
fn an_array_element_with_no_file_yet_round_trips_to_the_original() {
    // Arrange
    let home = scratch_home("array-round-trip");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    let command = "aetop hook start";

    // Act
    setup
        .apply_array_element(
            &session_start(),
            command,
            &hook_group(command),
            Owner::Aetop,
        )
        .expect("apply");
    setup.restore_all();

    // Assert
    assert_eq!(fs::read_to_string(&settings).expect("read"), CLAUDE);
}

#[test]
fn an_unrestorable_entry_prints_its_line_and_changes_nothing() {
    // Arrange
    let home = scratch_home("unrestorable");
    let settings = put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);
    setup
        .record_unrestorable("replaced a file that uninstall cannot put back")
        .expect("record");

    // Act
    let lines = setup.restore_all();

    // Assert
    assert_eq!(lines, ["replaced a file that uninstall cannot put back"]);
    assert_eq!(fs::read_to_string(&settings).expect("read"), CLAUDE);
    assert_eq!(
        manifest_on_disk(&home)["entries"][0]["kind"],
        json!("unrestorable")
    );
}

#[cfg(unix)]
#[test]
fn the_backups_folder_is_private_and_so_are_the_backup_and_the_manifest() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;

    // Arrange
    let home = scratch_home("modes");
    put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);

    // Act
    setup
        .apply_value(&env_key("FOO"), &json!("x"), Owner::Aetop)
        .expect("apply");
    setup
        .apply_value(&env_key("BAR"), &json!("y"), Owner::Aetop)
        .expect("apply");

    // Assert
    let backups = crate::util::paths::root_from(&home).join("backups");
    let files: Vec<_> = fs::read_dir(&backups)
        .expect("backups folder")
        .map(|e| e.expect("entry").path())
        .collect();
    assert_eq!(mode(&backups), 0o700);
    assert_eq!(files.len(), 1, "one backup for the first edit of the file");
    assert_eq!(mode(&files[0]), 0o600);
    assert_eq!(mode(&Setup::manifest_path(&home)), 0o600);
    assert_eq!(
        files[0].file_name().expect("name").to_string_lossy(),
        format!("settings.json.{NOW}")
    );
    assert_eq!(fs::read_to_string(&files[0]).expect("read"), CLAUDE);
}

#[test]
fn a_file_that_does_not_exist_yet_is_created_and_gets_no_backup() {
    // Arrange
    let home = scratch_home("no-file");
    let mut setup = open(&home);

    // Act
    setup
        .apply_value(&env_key("FOO"), &json!("x"), Owner::Aetop)
        .expect("apply");

    // Assert
    let text = fs::read_to_string(home.join(".claude/settings.json")).expect("created");
    assert_eq!(text, "{\n  \"env\": {\n    \"FOO\": \"x\"\n  }\n}\n");
    assert!(!crate::util::paths::root_from(&home)
        .join("backups")
        .exists());
}

#[test]
fn a_manifest_that_does_not_parse_or_has_another_version_is_not_overwritten() {
    for (text, expect) in [
        ("{\"version\": 1, \"entr", "setup.json"),
        ("{\"version\": 2, \"entries\": []}", "version 2"),
    ] {
        // Arrange
        let home = scratch_home("bad-manifest");
        let path = Setup::manifest_path(&home);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, text).expect("write");

        // Act
        let result = Setup::open(&home, Arc::new(Fixed));

        // Assert
        assert!(result.err().expect("an error").contains(expect));
        assert_eq!(fs::read_to_string(&path).expect("read"), text);
    }
}

#[test]
fn a_prior_that_was_absent_is_written_as_the_absent_object() {
    // Arrange
    let home = scratch_home("absent-prior");
    put(&home, ".claude/settings.json", CLAUDE);
    let mut setup = open(&home);

    // Act
    setup
        .apply_value(&env_key("NEW_KEY"), &json!("v"), Owner::Aetop)
        .expect("apply");

    // Assert
    assert_eq!(
        manifest_on_disk(&home)["entries"][0]["prior"],
        json!({"absent": true})
    );
}

/// The shared fixture, field for field. A change here is a change to the
/// manifest contract.
#[test]
fn a_setup_on_the_fixture_home_writes_the_shared_manifest_fixture() {
    // Arrange
    let home = scratch_home("fixture");
    put(
        &home,
        ".claude/settings.json",
        include_str!("../../../tests/fixtures/setup/telemetry-settings.json"),
    );
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/setup-manifest-v1.json"
    ))
    .expect("the fixture is JSON");
    let mut setup = open(&home);

    // Act
    for entry in fixture["entries"].as_array().expect("entries") {
        if entry["kind"] == "unrestorable" {
            let description = entry["description"].as_str().expect("description");
            setup
                .record_unrestorable(description)
                .expect("record the removal");
            continue;
        }
        let target = Target {
            file: entry["file"].as_str().expect("file").to_string(),
            format: Format::Json,
            key_path: serde_json::from_value(entry["key_path"].clone()).expect("key_path"),
        };
        let owner: Owner = serde_json::from_value(entry["owner"].clone()).expect("owner");
        if entry["kind"] == "array_element" {
            let command = entry["command"].as_str().expect("command");
            setup
                .apply_array_element(&target, command, &entry["written"], owner)
                .expect("apply");
        } else {
            setup
                .apply_value(&target, &entry["written"], owner)
                .expect("apply");
        }
    }

    // Assert
    assert_eq!(manifest_on_disk(&home), fixture);
}

#[test]
fn only_the_first_entry_of_a_file_setup_created_is_marked_and_a_rerun_keeps_the_mark() {
    // Arrange
    let home = scratch_home("manifest-created-file");
    put(&home, ".codex/config.toml", CODEX);
    let mut setup = open(&home);
    let codex = Target::new("~/.codex/config.toml", Format::Toml, &["notify"]);
    setup
        .apply_value(&env_key("A"), &json!("1"), Owner::Aetop)
        .expect("create the settings file");
    setup
        .apply_value(&env_key("B"), &json!("2"), Owner::Aetop)
        .expect("add a second key");
    setup
        .apply_value(&codex, &json!(["aetop"]), Owner::Aetop)
        .expect("edit a file that existed");

    // Act
    setup
        .apply_value(&env_key("A"), &json!("3"), Owner::Aetop)
        .expect("run again with a new value");

    // Assert
    let marks: Vec<bool> = open(&home)
        .manifest()
        .entries
        .iter()
        .map(|e| e.created_file)
        .collect();
    assert_eq!(marks, [true, false, false]);
}

#[test]
fn a_hook_the_user_already_had_gets_no_entry_and_survives_restore() {
    // Arrange
    let home = scratch_home("array-user-owned");
    let command = "aetop hook start";
    let text = serde_json::to_string(&json!({
        "hooks": {"SessionStart": [hook_group(command)]}
    }))
    .expect("encode");
    let settings = put(&home, ".claude/settings.json", &text);
    let mut setup = open(&home);

    // Act
    setup
        .apply_array_element(
            &session_start(),
            command,
            &hook_group(command),
            Owner::Aetop,
        )
        .expect("apply");
    let lines = setup.restore_all();

    // Assert
    assert!(setup.manifest().entries.is_empty());
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(fs::read_to_string(&settings).expect("read"), text);
}

#[cfg(unix)]
#[test]
fn a_symlinked_settings_file_stays_a_link_and_its_target_is_written() {
    use std::os::unix::fs::symlink;

    // Arrange
    let home = scratch_home("symlinked");
    let real = put(&home, "dotfiles/settings.json", CLAUDE);
    let link = home.join(".claude/settings.json");
    fs::create_dir_all(link.parent().expect("parent")).expect("folder");
    symlink(&real, &link).expect("link");
    let mut setup = open(&home);

    // Act
    setup
        .apply_value(&env_key("FOO"), &json!("x"), Owner::Aetop)
        .expect("apply");

    // Assert
    assert!(fs::symlink_metadata(&link).expect("meta").is_symlink());
    assert!(fs::read_to_string(&real).expect("read").contains("FOO"));
}

/// Applies `value` to `env.KEY` over a settings file that starts as `{}`.
fn applied_home(tag: &str, prior: &str, value: &str) -> (PathBuf, PathBuf) {
    let home = scratch_home(tag);
    let settings = put(
        &home,
        ".claude/settings.json",
        &format!("{{\"env\": {{\"KEY\": \"{prior}\"}}}}\n"),
    );
    open(&home)
        .apply_value(&env_key("KEY"), &json!(value), Owner::Aetop)
        .expect("the first setup");
    (home, settings)
}

/// A re-run that stages `value` and stops before it writes the file.
fn crash_before_write(home: &Path, value: &str) {
    let mut setup = open(home);
    let pending = setup
        .begin_value(&env_key("KEY"), &json!(value), Owner::Aetop)
        .expect("begin");
    drop(pending);
}

/// A re-run that stages `value` and writes the file, then stops before `commit`.
fn crash_after_write(home: &Path, settings: &Path, value: &str) {
    let mut setup = open(home);
    let pending = setup
        .begin_value(&env_key("KEY"), &json!(value), Owner::Aetop)
        .expect("begin")
        .expect("a change to make");
    fs::write(settings, pending.new_text.as_deref().expect("new text")).expect("the write lands");
}

fn key_in(settings: &Path) -> Value {
    let text = fs::read_to_string(settings).expect("read");
    serde_json::from_str::<Value>(&text).expect("JSON")["env"]["KEY"].clone()
}

#[test]
fn a_rerun_that_crashed_before_its_write_still_restores_the_prior_value() {
    // Arrange
    let (home, settings) = applied_home("rerun-crash-before-write", "P", "W1");
    crash_before_write(&home, "W2");

    // Act
    let lines = open(&home).restore_all();

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(key_in(&settings), json!("P"));
}

#[test]
fn a_value_the_user_set_after_a_crashed_rerun_is_left_alone_and_named() {
    // Arrange
    let (home, settings) = applied_home("rerun-crash-user-edit", "P", "W1");
    crash_before_write(&home, "W2");
    let edited = fs::read_to_string(&settings)
        .expect("read")
        .replace("W1", "U");
    fs::write(&settings, &edited).expect("the user edits the file");

    // Act
    let lines = open(&home).restore_all();

    // Assert
    assert_eq!(fs::read_to_string(&settings).expect("read"), edited);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("env.KEY"), "{lines:?}");
}

#[test]
fn two_reruns_that_crashed_before_their_writes_still_restore_the_prior_value() {
    // Arrange
    let (home, settings) = applied_home("rerun-crash-twice", "P", "W1");
    crash_before_write(&home, "W2");
    crash_before_write(&home, "W3");

    // Act
    let lines = open(&home).restore_all();

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(key_in(&settings), json!("P"));
}

#[test]
fn a_crash_after_a_write_then_another_crashed_rerun_still_restores_the_prior_value() {
    // Arrange
    let (home, settings) = applied_home("rerun-crash-after-write", "P", "W1");
    crash_after_write(&home, &settings, "W2");
    crash_before_write(&home, "W3");

    // Act
    let lines = open(&home).restore_all();

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(key_in(&settings), json!("P"));
}

#[test]
fn a_rerun_that_commits_leaves_no_accepted_values_in_the_manifest() {
    // Arrange
    let (home, _settings) = applied_home("rerun-commits", "P", "W1");
    crash_before_write(&home, "W2");

    // Act
    open(&home)
        .apply_value(&env_key("KEY"), &json!("W3"), Owner::Aetop)
        .expect("the re-run");

    // Assert
    let entry = &manifest_on_disk(&home)["entries"][0];
    assert_eq!(entry["written"], json!("W3"));
    assert_eq!(entry["state"], json!("applied"));
    assert!(entry.get("accepted").is_none(), "{entry}");
}

#[test]
fn a_manifest_written_before_accepted_existed_loads_unchanged() {
    // Arrange
    let home = scratch_home("old-manifest");
    let text = r#"{"version":1,"entries":[{"kind":"value","file":"~/.claude/settings.json","format":"json","key_path":["env","KEY"],"prior":"P","written":"W1","owner":"aetop","state":"applied"}]}"#;
    put(&home, ".config/ae/aetop/setup.json", text);

    // Act
    let setup = open(&home);

    // Assert
    assert!(matches!(
        &setup.manifest().entries[0].change,
        Change::Value { written, .. } if *written == json!("W1")
    ));
}
