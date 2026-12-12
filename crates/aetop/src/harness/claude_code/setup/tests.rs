// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Every test runs in a scratch home with scripted answers. None reads or
//! writes a real `~/.claude`, `~/.codex` or `~/.config`.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use super::*;
use crate::collector::{self, State};
use crate::run::Paths;
use crate::setup::consent::{Consent, PromptReader};
use crate::setup::manifest::Setup;
use crate::setup::{HarnessSetup, SetupContext};
use crate::util::scratch_dir;
use crate::util::time::Clock;

const CLAUDE: &str = include_str!("../../../../tests/fixtures/setup/claude-settings.json");
const SETTINGS_REL: &str = ".claude/settings.json";
const AETOP_PORT: u16 = 47_411;
const AETOP_TOKEN: &str = "aetop-test-token";
const AETOP_ENDPOINT: &str = "http://127.0.0.1:47411";
const AETOP_HEADERS: &str = "authorization=Bearer aetop-test-token";
const TOKEN_FETCH: &str = "limits.claude.tokenFetch";

struct Fixed;

impl Clock for Fixed {
    fn now_secs(&self) -> i64 {
        1_765_000_000
    }
}

/// Scripted answers. A question with no answer left fails the test.
#[derive(Default)]
struct Script {
    answers: VecDeque<String>,
    asked: Vec<String>,
}

impl Script {
    fn new(answers: &[&str]) -> Self {
        Self {
            answers: answers.iter().map(|a| (*a).to_string()).collect(),
            asked: Vec::new(),
        }
    }
}

impl PromptReader for Script {
    fn read_answer(&mut self, question: &str) -> String {
        self.asked.push(question.to_string());
        self.answers
            .pop_front()
            .unwrap_or_else(|| panic!("no answer left for: {question}"))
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

/// The settings fixture without its telemetry endpoint, as on a machine where
/// no collector was set up.
fn claude_settings() -> String {
    let mut settings: Value = serde_json::from_str(CLAUDE).expect("JSON");
    settings["env"]
        .as_object_mut()
        .expect("an env object")
        .remove("OTEL_EXPORTER_OTLP_ENDPOINT");
    serde_json::to_string_pretty(&settings).expect("render") + "\n"
}

fn entry_for<'a>(manifest: &'a Value, key: &str) -> &'a Value {
    manifest["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["key_path"] == json!(["env", key]))
        .unwrap_or_else(|| panic!("no entry for {key}"))
}

fn settings_path(home: &Path) -> PathBuf {
    home.join(SETTINGS_REL)
}

fn read_settings(home: &Path) -> Value {
    let text = fs::read_to_string(settings_path(home)).expect("read settings.json");
    serde_json::from_str(&text).expect("settings.json is JSON")
}

fn env_of(settings: &Value) -> &Value {
    &settings["env"]
}

/// Names the collector port and token aetop's settings must carry.
fn seed_collector_state(home: &Path, port: u16) {
    let state = State {
        port,
        token: AETOP_TOKEN.to_string(),
        ..State::default()
    };
    let path = collector::state_path(&Paths::from_home(home));
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the data folder");
    fs::write(path, serde_json::to_vec(&state).expect("encode")).expect("write collector.json");
}

fn manifest_on_disk(home: &Path) -> Value {
    let text = fs::read_to_string(Setup::manifest_path(home)).expect("read setup.json");
    serde_json::from_str(&text).expect("setup.json is JSON")
}

fn token_fetch(home: &Path) -> Option<Value> {
    crate::config::stored_strict(home, TOKEN_FETCH).expect("config.json reads")
}

/// A scratch home with aetop's collector state already recorded.
fn home_with_state(tag: &str) -> PathBuf {
    let home = scratch_home(tag);
    seed_collector_state(&home, AETOP_PORT);
    home
}

fn run_setup_on(home: &Path, consent: &mut Consent<'_>) -> Result<Vec<String>, String> {
    let mut setup = Setup::open(home, Arc::new(Fixed)).expect("open the manifest");
    let mut ctx = SetupContext {
        setup: &mut setup,
        consent,
    };
    ClaudeCodeSetup.setup(&mut ctx)
}

/// `aetop setup --yes`.
fn setup_yes(home: &Path) -> Result<Vec<String>, String> {
    run_setup_on(home, &mut Consent::Yes)
}

#[test]
fn a_fresh_install_writes_the_env_the_hooks_and_the_token_answer() {
    // Arrange
    let home = home_with_state("fresh");
    put(&home, SETTINGS_REL, &claude_settings());

    // Act
    let lines = setup_yes(&home).expect("setup");

    // Assert
    let settings = read_settings(&home);
    let env = env_of(&settings);
    assert_eq!(env["FOO"], "bar");
    assert_eq!(env["CLAUDE_CODE_ENABLE_TELEMETRY"], "1");
    assert_eq!(env["OTEL_LOGS_EXPORTER"], "otlp");
    assert_eq!(env["OTEL_METRICS_EXPORTER"], "otlp");
    assert_eq!(env["OTEL_TRACES_EXPORTER"], "none");
    assert_eq!(env["OTEL_EXPORTER_OTLP_PROTOCOL"], "http/json");
    assert_eq!(env["OTEL_EXPORTER_OTLP_ENDPOINT"], AETOP_ENDPOINT);
    assert_eq!(env["OTEL_EXPORTER_OTLP_HEADERS"], AETOP_HEADERS);
    assert_eq!(env["OTEL_METRICS_INCLUDE_ACCOUNT_UUID"], "false");
    assert_eq!(env["OTEL_LOG_TOOL_DETAILS"], "1");
    let hook_commands = |event: &str| -> Vec<String> {
        settings["hooks"][event]
            .as_array()
            .expect("hook groups")
            .iter()
            .flat_map(|g| g["hooks"].as_array().expect("hooks").iter())
            .map(|h| h["command"].as_str().expect("command").to_string())
            .collect()
    };
    assert_eq!(hook_commands("SessionStart"), ["aetop hook start"]);
    assert_eq!(
        hook_commands("Stop"),
        ["notify-send done", "aetop hook stop"]
    );
    assert_eq!(hook_commands("Notification"), ["aetop hook waiting"]);
    assert_eq!(token_fetch(&home), Some(json!(true)));
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn every_key_setup_added_is_aetops_and_a_missing_endpoint_is_its_prior() {
    // Arrange
    let home = home_with_state("owners");
    put(&home, SETTINGS_REL, &claude_settings());

    // Act
    setup_yes(&home).expect("setup");

    // Assert
    let manifest = manifest_on_disk(&home);
    let entries = manifest["entries"].as_array().expect("entries");
    assert!(entries.iter().all(|e| e["owner"] == "aetop"));
    assert!(entries.iter().all(|e| e["state"] == "applied"));
    let endpoint = entry_for(&manifest, "OTEL_EXPORTER_OTLP_ENDPOINT");
    assert_eq!(endpoint["prior"], json!({"absent": true}));
    assert_eq!(endpoint["written"], AETOP_ENDPOINT);
    assert_eq!(
        entries
            .iter()
            .filter(|e| e["kind"] == "array_element")
            .count(),
        3
    );
}

#[test]
fn a_re_run_adds_no_hook_and_changes_nothing() {
    // Arrange
    let home = home_with_state("rerun");
    put(&home, SETTINGS_REL, &claude_settings());
    setup_yes(&home).expect("first setup");
    let settings_after_first = fs::read_to_string(settings_path(&home)).expect("read");
    let manifest_after_first = manifest_on_disk(&home);

    // Act
    setup_yes(&home).expect("second setup");

    // Assert
    assert_eq!(
        fs::read_to_string(settings_path(&home)).expect("read"),
        settings_after_first
    );
    assert_eq!(manifest_on_disk(&home), manifest_after_first);
}

#[test]
fn yes_stores_the_token_answer_as_true_without_asking() {
    // Arrange
    let home = home_with_state("yes-token");

    // Act
    setup_yes(&home).expect("setup");

    // Assert
    assert_eq!(token_fetch(&home), Some(json!(true)));
}

#[test]
fn the_token_question_takes_the_typed_answer_and_an_empty_one_means_yes() {
    for (typed, stored) in [("", true), ("y", true), ("n", false), ("no", false)] {
        // Arrange
        let home = home_with_state("token-answer");
        let mut script = Script::new(&[typed]);

        // Act
        run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");

        // Assert
        assert_eq!(token_fetch(&home), Some(json!(stored)), "answer {typed:?}");
        assert_eq!(script.asked.len(), 1, "{:?}", script.asked);
        assert!(script.asked[0].contains("token"), "{:?}", script.asked);
    }
}

#[test]
fn a_re_run_does_not_ask_the_token_question_again() {
    // Arrange
    let home = home_with_state("token-once");
    let mut first = Script::new(&["n"]);
    run_setup_on(&home, &mut Consent::Ask(&mut first)).expect("first setup");
    let mut second = Script::new(&[]);

    // Act
    run_setup_on(&home, &mut Consent::Ask(&mut second)).expect("second setup");

    // Assert
    assert!(second.asked.is_empty(), "{:?}", second.asked);
    assert_eq!(token_fetch(&home), Some(json!(false)));
}

mod own_collector;
mod uninstall;

#[test]
fn a_settings_file_that_does_not_parse_is_left_alone_with_one_line_and_no_entries() {
    for text in ["{\"env\": ", "[1]"] {
        // Arrange
        let home = scratch_home("malformed");
        let settings = put(&home, SETTINGS_REL, text);
        let mut script = Script::new(&[]);

        // Act
        let result = run_setup_on(&home, &mut Consent::Ask(&mut script));

        // Assert
        let line = result.expect_err("a stop");
        assert!(!line.contains('\n'), "{line}");
        assert!(line.contains("~/.claude/settings.json"), "{line}");
        assert!(line.contains("untouched"), "{line}");
        assert_eq!(fs::read_to_string(&settings).expect("read"), text);
        assert!(!Setup::manifest_path(&home).exists());
        assert!(script.asked.is_empty(), "{:?}", script.asked);
        assert_eq!(token_fetch(&home), None);
        assert!(!collector::state_path(&Paths::from_home(&home)).exists());
    }
}
