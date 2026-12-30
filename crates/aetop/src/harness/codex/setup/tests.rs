// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Every test runs in a scratch home with scripted answers. None reads or
//! writes a real `~/.codex`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;
use crate::setup::consent::Consent;
use crate::setup::manifest::Setup;
use crate::setup::testing::{put, scratch_home, seed_collector_state, Script};

mod otel;

const CODEX: &str = include_str!("../../../../tests/fixtures/setup/codex-config.toml");
const CODEX_WITH_NOTIFY: &str =
    include_str!("../../../../tests/fixtures/setup/codex-config-notify.toml");
const CONFIG_REL: &str = ".codex/config.toml";
const OUR_NOTIFY: &str = "notify = [\"aetop\", \"hook\", \"turn\"]";
const CHAINED_NOTIFY: &str =
    "notify = [\"aetop\", \"hook\", \"turn\", \"--then\", \"notify-send\", \"Codex\"]";
const COLLECTOR_PORT: u16 = 47_411;
const COLLECTOR_TOKEN: &str = "aetop-test-token";

fn run_setup_on(home: &Path, consent: &mut Consent<'_>) -> Result<Vec<String>, String> {
    let mut setup = Setup::open(home, crate::util::time::SharedClock::Fixed(1_765_000_000))
        .expect("open the manifest");
    let mut ctx = SetupContext {
        setup: &mut setup,
        consent,
        overwrite_telemetry: None,
    };
    CodexSetup.setup(&mut ctx)
}

fn uninstall(home: &Path) -> Vec<String> {
    Setup::open(home, crate::util::time::SharedClock::Fixed(1_765_000_000))
        .expect("open the manifest")
        .restore_all()
}

fn read_config(home: &Path) -> String {
    fs::read_to_string(home.join(CONFIG_REL)).expect("read config.toml")
}

fn entry_count(home: &Path) -> usize {
    let text = fs::read_to_string(Setup::manifest_path(home)).expect("read setup.json");
    let manifest: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    manifest["entries"].as_array().expect("entries").len()
}

/// A scratch home with aetop's collector state already recorded.
fn home_with_state(tag: &str) -> PathBuf {
    let home = scratch_home(tag);
    seed_collector_state(&home, COLLECTOR_PORT, COLLECTOR_TOKEN);
    home
}

fn home_with(tag: &str, config: &str) -> PathBuf {
    let home = home_with_state(tag);
    put(&home, CONFIG_REL, config);
    home
}

/// Whether the manifest has an entry for the `notify` key.
fn records_notify(home: &Path) -> bool {
    let text = fs::read_to_string(Setup::manifest_path(home)).unwrap_or_default();
    text.contains("\"notify\"")
}

#[test]
fn without_a_notify_setup_writes_one_and_uninstall_removes_it_keeping_every_comment() {
    // Arrange
    let home = home_with("codex-fresh", CODEX);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Yes).expect("setup");
    let edited = read_config(&home);
    let restored = uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert!(edited.contains(OUR_NOTIFY), "{edited}");
    assert!(edited.contains("# Codex config, edited by hand."));
    assert!(edited.contains("model = \"gpt-5\"  # default model"));
    assert!(edited.contains("# Show a desktop note when a turn ends."));
    assert!(restored.is_empty(), "{restored:?}");
    assert_eq!(read_config(&home), CODEX);
}

#[test]
fn an_existing_notify_is_chained_on_a_yes_and_uninstall_puts_it_back() {
    // Arrange
    let home = home_with("codex-chain", CODEX_WITH_NOTIFY);
    let mut script = Script::new(&["y"]);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");
    let edited = read_config(&home);
    let restored = uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(script.asked.len(), 1, "{:?}", script.asked);
    assert!(edited.contains(CHAINED_NOTIFY), "{edited}");
    assert!(
        edited.contains("# another program's desktop note"),
        "{edited}"
    );
    assert!(restored.is_empty(), "{restored:?}");
    assert_eq!(read_config(&home), CODEX_WITH_NOTIFY);
}

#[test]
fn an_existing_notify_is_skipped_on_a_no_or_an_unclear_answer() {
    for typed in ["n", "what"] {
        // Arrange
        let home = home_with("codex-skip", CODEX_WITH_NOTIFY);
        let mut script = Script::new(&[typed]);

        // Act
        let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");

        // Assert
        assert!(
            read_config(&home).contains("notify = [\"notify-send\""),
            "answer {typed:?}"
        );
        assert!(!records_notify(&home), "answer {typed:?}");
        assert_eq!(script.asked.len(), 1, "{:?}", script.asked);
        assert!(lines.is_empty(), "{lines:?}");
    }
}

#[test]
fn under_yes_an_existing_notify_is_chained_without_a_line() {
    // Arrange
    let home = home_with("codex-yes-existing", CODEX_WITH_NOTIFY);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Yes).expect("setup");

    // Assert
    assert!(read_config(&home).contains(CHAINED_NOTIFY));
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn a_notify_that_is_not_a_list_of_words_is_left_with_one_line() {
    for value in ["\"say done\"", "[\"say\", 1]"] {
        // Arrange
        let config = format!("notify = {value}\n");
        let home = home_with("codex-odd-notify", &config);

        // Act
        let lines = run_setup_on(&home, &mut Consent::Yes).expect("setup");

        // Assert
        assert!(read_config(&home).contains(config.trim()), "{value}");
        assert!(!records_notify(&home), "{value}");
        assert_eq!(lines, [UNREADABLE_LINE], "{value}");
    }
}

#[test]
fn an_empty_notify_list_becomes_ours_with_nothing_chained() {
    // Arrange
    let home = home_with("codex-empty-notify", "notify = []\n");

    // Act
    run_setup_on(&home, &mut Consent::Yes).expect("setup");

    // Assert
    assert!(read_config(&home).contains(OUR_NOTIFY));
}

#[test]
fn a_re_run_changes_nothing_and_asks_nothing() {
    for (tag, config, answers) in [
        ("codex-rerun-fresh", CODEX, &[][..]),
        ("codex-rerun-chained", CODEX_WITH_NOTIFY, &["y"][..]),
    ] {
        // Arrange
        let home = home_with(tag, config);
        run_setup_on(&home, &mut Consent::Ask(&mut Script::new(answers))).expect("first setup");
        let config_after_first = read_config(&home);
        let entries_after_first = entry_count(&home);
        let mut script = Script::new(&[]);

        // Act
        let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("second setup");

        // Assert
        assert_eq!(read_config(&home), config_after_first, "{tag}");
        assert_eq!(entry_count(&home), entries_after_first, "{tag}");
        assert!(script.asked.is_empty(), "{tag}: {:?}", script.asked);
        assert!(lines.is_empty(), "{tag}: {lines:?}");
    }
}

#[test]
fn a_config_that_does_not_parse_is_left_alone_with_one_line() {
    // Arrange
    let home = home_with("codex-malformed", "a = \n[x");

    // Act
    let line = run_setup_on(&home, &mut Consent::Yes).expect_err("a stop");

    // Assert
    assert!(!line.contains('\n'), "{line}");
    assert!(line.contains("~/.codex/config.toml"), "{line}");
    assert!(line.contains("untouched"), "{line}");
    assert_eq!(read_config(&home), "a = \n[x");
    assert!(!Setup::manifest_path(&home).exists());
}

#[test]
fn a_home_with_no_codex_config_gets_one_and_uninstall_empties_it() {
    // Arrange
    let home = home_with_state("codex-no-file");

    // Act
    run_setup_on(&home, &mut Consent::Yes).expect("setup");
    let edited = read_config(&home);
    uninstall(&home);

    // Assert
    assert!(edited.starts_with(OUR_NOTIFY), "{edited}");
    assert!(read_config(&home).trim().is_empty());
}

#[test]
fn the_written_notify_is_one_array_value_in_the_manifest() {
    // Arrange
    let home = home_with("codex-manifest", CODEX_WITH_NOTIFY);

    // Act
    run_setup_on(&home, &mut Consent::Ask(&mut Script::new(&["y"]))).expect("setup");

    // Assert
    let text = fs::read_to_string(Setup::manifest_path(&home)).expect("read");
    let manifest: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let entry = &manifest["entries"][0];
    assert_eq!(entry["kind"], "value");
    assert_eq!(entry["file"], "~/.codex/config.toml");
    assert_eq!(entry["format"], "toml");
    assert_eq!(entry["key_path"], json!(["notify"]));
    assert_eq!(entry["prior"], json!(["notify-send", "Codex"]));
    assert_eq!(
        entry["written"],
        json!(["aetop", "hook", "turn", "--then", "notify-send", "Codex"])
    );
    assert_eq!(entry["owner"], "aetop");
}
