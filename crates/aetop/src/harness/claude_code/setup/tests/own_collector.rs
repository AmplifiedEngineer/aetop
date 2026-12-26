// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! A telemetry endpoint the user set up for their own collector.

use super::*;

const OWN_ENDPOINT: &str = "https://otel.example.com:4318";
const OWN_HEADERS: &str = "x-api-key=own-collector-key";

/// A home whose settings send Claude Code's telemetry to the user's own
/// collector.
fn own_collector_home(tag: &str) -> PathBuf {
    let home = home_with_state(tag);
    let settings = json!({
        "env": {
            "OTEL_EXPORTER_OTLP_ENDPOINT": OWN_ENDPOINT,
            "OTEL_EXPORTER_OTLP_HEADERS": OWN_HEADERS,
        }
    });
    put(&home, SETTINGS_REL, &settings.to_string());
    home
}

fn run_with_answers(home: &Path, answers: &[&str]) -> (Vec<String>, Vec<String>) {
    let mut script = Script::new(answers);
    let lines = run_setup_on(home, &mut Consent::Ask(&mut script)).expect("setup");
    (lines, script.asked)
}

fn assert_kept(home: &Path, lines: &[String]) {
    let settings = read_settings(home);
    let env = env_of(&settings);
    assert_eq!(env["OTEL_EXPORTER_OTLP_ENDPOINT"], OWN_ENDPOINT);
    assert_eq!(env["OTEL_EXPORTER_OTLP_HEADERS"], OWN_HEADERS);
    assert!(env.get("CLAUDE_CODE_ENABLE_TELEMETRY").is_none(), "{env}");
    let manifest = manifest_on_disk(home);
    let entries = manifest["entries"].as_array().expect("entries");
    assert!(
        entries.iter().all(|e| e["key_path"][0] != "env"),
        "{entries:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains(OWN_ENDPOINT)),
        "{lines:?}"
    );
}

#[test]
fn keep_telemetry_leaves_the_users_own_endpoint_without_a_question() {
    // Arrange
    let home = own_collector_home("own-keep");
    let mut script = Script::new(&[]);

    // Act
    let lines = run_setup_with(&home, &mut Consent::Ask(&mut script), Some(false)).expect("setup");

    // Assert
    assert_kept(&home, &lines);
}

#[test]
fn the_user_is_asked_and_a_no_keeps_their_endpoint() {
    // Arrange
    let home = own_collector_home("own-no");

    // Act
    let (lines, asked) = run_with_answers(&home, &["n"]);

    // Assert
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains(OWN_ENDPOINT), "{asked:?}");
    assert!(asked[0].contains("Overwrite"), "{asked:?}");
    assert!(asked[0].ends_with("[Y/n]"), "{asked:?}");
    assert_kept(&home, &lines);
}

#[test]
fn enter_and_the_yes_flag_overwrite_the_endpoint_and_say_so() {
    // Arrange
    let entered = own_collector_home("own-enter");
    let flagged = own_collector_home("own-yes");

    // Act
    let (enter_lines, _) = run_with_answers(&entered, &[""]);
    let yes_lines = setup_yes(&flagged).expect("setup");

    // Assert
    for (home, lines) in [(entered, enter_lines), (flagged, yes_lines)] {
        assert_eq!(
            env_of(&read_settings(&home))["OTEL_EXPORTER_OTLP_ENDPOINT"],
            AETOP_ENDPOINT
        );
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(OWN_ENDPOINT), "{lines:?}");
        assert!(!lines[0].contains(OWN_HEADERS), "{lines:?}");
    }
}

#[test]
fn an_endpoint_changed_after_setup_gets_the_question_and_becomes_the_prior() {
    // Arrange
    let home = home_with_state("own-later");
    put(&home, SETTINGS_REL, &claude_settings());
    setup_yes(&home).expect("first setup");
    let mut settings = read_settings(&home);
    settings["env"]["OTEL_EXPORTER_OTLP_ENDPOINT"] = json!(OWN_ENDPOINT);
    put(&home, SETTINGS_REL, &settings.to_string());

    // Act
    let (_, asked) = run_with_answers(&home, &["y"]);

    // Assert
    assert!(asked[0].contains(OWN_ENDPOINT), "{asked:?}");
    let manifest = manifest_on_disk(&home);
    let endpoint = entry_for(&manifest, "OTEL_EXPORTER_OTLP_ENDPOINT");
    assert_eq!(endpoint["prior"], OWN_ENDPOINT);
    assert_eq!(endpoint["written"], AETOP_ENDPOINT);
}

#[test]
fn a_yes_points_telemetry_at_aetop_and_keeps_the_users_values_as_prior() {
    // Arrange
    let home = own_collector_home("own-replace");

    // Act
    run_with_answers(&home, &["y", "y"]);

    // Assert
    let settings = read_settings(&home);
    assert_eq!(
        env_of(&settings)["OTEL_EXPORTER_OTLP_ENDPOINT"],
        AETOP_ENDPOINT
    );
    let manifest = manifest_on_disk(&home);
    assert_eq!(
        entry_for(&manifest, "OTEL_EXPORTER_OTLP_ENDPOINT")["prior"],
        OWN_ENDPOINT
    );
    assert_eq!(
        entry_for(&manifest, "OTEL_EXPORTER_OTLP_HEADERS")["prior"],
        OWN_HEADERS
    );
}

#[test]
fn an_endpoint_at_another_local_port_gets_the_question() {
    // Arrange
    let home = home_with_state("own-local");
    put(&home, SETTINGS_REL, CLAUDE);

    // Act
    let (lines, asked) = run_with_answers(&home, &["n", "y"]);

    // Assert
    assert!(asked[0].contains("http://127.0.0.1:4318"), "{asked:?}");
    let settings = read_settings(&home);
    assert_eq!(
        env_of(&settings)["OTEL_EXPORTER_OTLP_ENDPOINT"],
        "http://127.0.0.1:4318"
    );
    assert!(
        lines.iter().any(|line| line.contains("127.0.0.1:4318")),
        "{lines:?}"
    );
}

#[test]
fn a_re_run_replaces_aetops_own_endpoint_without_a_question() {
    // Arrange
    let home = home_with_state("own-rerun");
    put(&home, SETTINGS_REL, &claude_settings());
    setup_yes(&home).expect("first setup");

    // Act
    let (_, asked) = run_with_answers(&home, &["n"]);

    // Assert
    assert!(asked.is_empty(), "{asked:?}");
    let settings = read_settings(&home);
    assert_eq!(
        env_of(&settings)["OTEL_EXPORTER_OTLP_ENDPOINT"],
        AETOP_ENDPOINT
    );
}

#[test]
fn a_per_signal_endpoint_or_header_alone_is_the_users_own() {
    for key in [
        "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
        "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
        "OTEL_EXPORTER_OTLP_HEADERS",
        "OTEL_EXPORTER_OTLP_LOGS_HEADERS",
    ] {
        // Arrange
        let home = home_with_state("own-signal");
        put(
            &home,
            SETTINGS_REL,
            &json!({"env": {key: OWN_HEADERS}}).to_string(),
        );

        // Act
        let (lines, asked) = run_with_answers(&home, &["n"]);

        // Assert
        assert_eq!(asked.len(), 1, "{key}: {asked:?}");
        if key.ends_with("HEADERS") {
            assert!(asked[0].contains(key), "{key}: {asked:?}");
            assert!(!asked[0].contains(OWN_HEADERS), "{key}: {asked:?}");
        }
        let env = env_of(&read_settings(&home)).clone();
        assert_eq!(env[key], OWN_HEADERS, "{key}");
        assert!(env.get("CLAUDE_CODE_ENABLE_TELEMETRY").is_none(), "{env}");
        assert_eq!(lines.len(), 1, "{key}: {lines:?}");
    }
}

#[test]
fn a_yes_also_points_a_per_signal_endpoint_at_aetop() {
    // Arrange
    let home = home_with_state("own-signal-replace");
    put(
        &home,
        SETTINGS_REL,
        &json!({"env": {"OTEL_EXPORTER_OTLP_LOGS_ENDPOINT": OWN_ENDPOINT}}).to_string(),
    );

    // Act
    run_with_answers(&home, &["y", "n"]);

    // Assert
    let env = env_of(&read_settings(&home)).clone();
    assert_eq!(
        env["OTEL_EXPORTER_OTLP_LOGS_ENDPOINT"],
        format!("{AETOP_ENDPOINT}/v1/logs")
    );
}
