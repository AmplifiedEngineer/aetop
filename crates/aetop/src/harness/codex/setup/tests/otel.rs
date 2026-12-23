// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `[otel]` keys setup writes, and what it does with a table that is
//! already there.

use serde_json::{json, Value};

use super::*;
use crate::setup::manifest::{Format, Target};

const WITH_OTEL: &str = include_str!("../../../../../tests/fixtures/setup/codex-config-otel.toml");
const WITH_ENVIRONMENT: &str =
    include_str!("../../../../../tests/fixtures/setup/codex-config-otel-environment.toml");
const ENDPOINT: &str = "http://127.0.0.1:47411/v1/logs";

/// The value of `otel` as the config holds it.
fn otel_table(home: &Path) -> Option<Value> {
    let setup = Setup::open(home, crate::util::time::SharedClock::Fixed(1_765_000_000))
        .expect("open the manifest");
    setup
        .current_value(&Target::new(CONFIG_FILE, Format::Toml, &["otel"]))
        .expect("the config reads")
}

fn aetop_otel(endpoint: &str) -> Value {
    json!({
        "log_user_prompt": false,
        "exporter": {"otlp-http": {
            "endpoint": endpoint,
            "protocol": "json",
            "headers": {"authorization": "Bearer aetop-test-token"}
        }},
        "trace_exporter": "none"
    })
}

#[test]
fn without_an_otel_table_setup_adds_the_json_exporter_and_uninstall_removes_it() {
    // Arrange
    let home = home_with("codex-otel-fresh", CODEX);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Yes).expect("setup");
    let edited = read_config(&home);
    let table = otel_table(&home);
    let restored = uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(table, Some(aetop_otel(ENDPOINT)));
    assert!(edited.contains("# Codex config, edited by hand."));
    assert!(edited.contains("# Show a desktop note when a turn ends."));
    assert!(restored.is_empty(), "{restored:?}");
    assert_eq!(read_config(&home), CODEX);
}

#[test]
fn an_existing_exporter_is_replaced_on_a_yes_and_uninstall_puts_it_back() {
    // Arrange
    let home = home_with("codex-otel-replace", WITH_OTEL);
    let mut script = Script::new(&["y"]);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");
    let table = otel_table(&home).expect("an otel table");
    let restored = uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(script.asked.len(), 1, "{:?}", script.asked);
    assert_eq!(table["exporter"], aetop_otel(ENDPOINT)["exporter"]);
    assert_eq!(table["log_user_prompt"], json!(false));
    assert_eq!(table["environment"], json!("staging"));
    assert!(restored.is_empty(), "{restored:?}");
    assert_eq!(read_config(&home), WITH_OTEL);
}

#[test]
fn an_existing_exporter_is_skipped_on_a_no_or_an_empty_answer() {
    for typed in ["n", ""] {
        // Arrange
        let home = home_with("codex-otel-skip", WITH_OTEL);
        let mut script = Script::new(&[typed]);
        let before = otel_table(&home);

        // Act
        let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");

        // Assert
        assert_eq!(otel_table(&home), before, "answer {typed:?}");
        assert_eq!(script.asked.len(), 1, "{:?}", script.asked);
        assert!(lines.is_empty(), "{lines:?}");
    }
}

#[test]
fn under_yes_an_existing_exporter_is_skipped_with_one_line_that_shows_no_value() {
    // Arrange
    let home = home_with("codex-otel-yes", WITH_OTEL);
    let before = otel_table(&home);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Yes).expect("setup");

    // Assert
    assert_eq!(otel_table(&home), before);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("otel"), "{lines:?}");
    assert!(!lines[0].contains("example.com"), "{lines:?}");
}

#[test]
fn an_otel_table_with_no_exporter_keys_is_filled_without_a_question() {
    // Arrange
    let home = home_with("codex-otel-environment", WITH_ENVIRONMENT);
    let mut script = Script::new(&[]);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");
    let table = otel_table(&home).expect("an otel table");
    uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert!(script.asked.is_empty(), "{:?}", script.asked);
    assert_eq!(table["environment"], json!("staging"));
    assert_eq!(table["exporter"], aetop_otel(ENDPOINT)["exporter"]);
    assert_eq!(read_config(&home), WITH_ENVIRONMENT);
}

#[test]
fn a_re_run_after_the_collector_moved_sets_the_exporter_to_it_without_a_question() {
    // Arrange
    let home = home_with("codex-otel-moved", CODEX);
    run_setup_on(&home, &mut Consent::Yes).expect("first setup");
    seed_collector_state(&home, 47_412, COLLECTOR_TOKEN);
    let mut script = Script::new(&[]);

    // Act
    let lines = run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("second setup");
    let table = otel_table(&home);
    uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    assert!(script.asked.is_empty(), "{:?}", script.asked);
    assert_eq!(table, Some(aetop_otel("http://127.0.0.1:47412/v1/logs")));
    assert_eq!(read_config(&home), CODEX);
}
