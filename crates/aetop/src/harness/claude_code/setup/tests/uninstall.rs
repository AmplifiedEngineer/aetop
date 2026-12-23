// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Uninstall of what setup wrote to Claude Code's settings.

use super::*;

fn uninstall(home: &Path) -> Vec<String> {
    let setup = Setup::open(home, crate::util::time::SharedClock::Fixed(1_765_000_000))
        .expect("open the manifest");
    setup.restore_all()
}

#[test]
fn uninstall_removes_aetops_keys_and_hooks_and_keeps_the_users_own() {
    // Arrange
    let home = home_with_state("uninstall-own");
    let original = claude_settings();
    put(&home, SETTINGS_REL, &original);
    setup_yes(&home).expect("setup");

    // Act
    let lines = uninstall(&home);

    // Assert
    assert!(lines.is_empty(), "{lines:?}");
    let expected: Value = serde_json::from_str(&original).expect("JSON");
    assert_eq!(read_settings(&home), expected);
}

#[test]
fn uninstall_puts_a_replaced_endpoint_back() {
    // Arrange
    let home = home_with_state("uninstall-endpoint");
    put(&home, SETTINGS_REL, CLAUDE);
    let mut script = Script::new(&["y", "y"]);
    run_setup_on(&home, &mut Consent::Ask(&mut script)).expect("setup");

    // Act
    uninstall(&home);

    // Assert
    let settings = read_settings(&home);
    let env = env_of(&settings);
    assert_eq!(env["OTEL_EXPORTER_OTLP_ENDPOINT"], "http://127.0.0.1:4318");
    assert!(env.get("OTEL_LOG_TOOL_DETAILS").is_none(), "{env}");
}
