// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop setup` and `aetop uninstall` as a user runs them, on a scratch home.
//! Every run answers its own questions (`--yes` or piped answers), so nothing
//! waits on a terminal, and no run reaches a real `~/.claude`, `~/.codex`,
//! `~/.ae` or the Keychain. Each setup run passes `--no-daemon`, because a
//! background service would load into the real login session.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const CLAUDE: &str = include_str!("fixtures/setup/claude-settings.json");
const CODEX: &str = include_str!("fixtures/setup/codex-config.toml");
const CODEX_WITH_NOTIFY: &str = include_str!("fixtures/setup/codex-config-notify.toml");
const SETTINGS_REL: &str = ".claude/settings.json";
const CODEX_REL: &str = ".codex/config.toml";
const MANIFEST_REL: &str = ".ae/aetop/setup.json";

fn scratch_home(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("aetop-setup-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("create home");
    home
}

fn put(home: &Path, rel: &str, text: &str) {
    let path = home.join(rel);
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the folder");
    fs::write(path, text).expect("write the file");
}

/// Runs the binary with `stdin` piped in, so a question reads from it.
fn aetop(home: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aetop"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("AETOP_TZ")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the binary");
    // A command that needs no answer closes the pipe, which is fine here.
    let _ = child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes());
    child.wait_with_output().expect("wait for the binary")
}

fn assert_success(out: &Output, what: &str) {
    assert!(out.status.success(), "{what}: {out:?}");
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn setup_then_uninstall_leaves_every_fixture_byte_identical() {
    // `None` runs `setup --yes`; `Some` pipes the answers to the questions.
    let cases: [(&str, &str, &str, Option<&str>); 4] = [
        ("claude-format", CLAUDE, CODEX, None),
        (
            "claude-endpoint-replaced",
            CLAUDE,
            CODEX,
            Some("all\ny\ny\n"),
        ),
        ("codex-notify", CLAUDE, CODEX_WITH_NOTIFY, None),
        ("codex-comments", "{}\n", CODEX, None),
    ];
    for (tag, settings, codex, answers) in cases {
        // Arrange
        let home = scratch_home(tag);
        put(&home, SETTINGS_REL, settings);
        put(&home, CODEX_REL, codex);

        // Act
        let setup = match answers {
            Some(typed) => aetop(&home, &["setup", "--no-daemon"], typed),
            None => aetop(&home, &["setup", "--yes", "--no-daemon"], ""),
        };
        let changed = fs::read_to_string(home.join(SETTINGS_REL)).expect("read settings");
        let uninstall = aetop(&home, &["uninstall"], "");

        // Assert
        assert_success(&setup, tag);
        assert_ne!(changed, settings, "{tag}: setup changed nothing");
        assert_success(&uninstall, tag);
        assert_eq!(
            fs::read_to_string(home.join(SETTINGS_REL)).expect("read settings"),
            settings,
            "{tag}"
        );
        assert_eq!(
            fs::read_to_string(home.join(CODEX_REL)).expect("read codex config"),
            codex,
            "{tag}"
        );
        assert!(!home.join(MANIFEST_REL).exists(), "{tag}");
    }
}

#[test]
fn setup_then_uninstall_on_an_empty_home_leaves_no_harness_file() {
    // Arrange
    let home = scratch_home("empty");

    // Act
    let setup = aetop(&home, &["setup", "--yes", "--no-daemon"], "");
    let uninstall = aetop(&home, &["uninstall"], "");

    // Assert
    assert_success(&setup, "setup");
    assert_success(&uninstall, "uninstall");
    assert!(!home.join(".claude").exists());
    assert!(!home.join(".codex").exists());
    assert!(!home.join(MANIFEST_REL).exists());
}

#[test]
fn a_piped_answer_picks_the_harness() {
    // Arrange
    let home = scratch_home("pick");

    // Act
    let out = aetop(&home, &["setup", "--no-daemon"], "codex\n");

    // Assert
    assert_success(&out, "setup");
    assert!(home.join(CODEX_REL).is_file());
    assert!(!home.join(".claude").exists());
}

#[test]
fn the_harness_flag_limits_setup_to_one_harness() {
    for (flag, claude, codex) in [("claude", true, false), ("codex", false, true)] {
        // Arrange
        let home = scratch_home(flag);

        // Act
        let out = aetop(
            &home,
            &["setup", "--harness", flag, "--yes", "--no-daemon"],
            "",
        );

        // Assert
        assert_success(&out, flag);
        assert_eq!(home.join(SETTINGS_REL).is_file(), claude, "{flag}");
        assert_eq!(home.join(CODEX_REL).is_file(), codex, "{flag}");
    }
}

#[test]
fn uninstall_with_no_manifest_prints_one_line_and_exits_zero() {
    // Arrange
    let home = scratch_home("no-manifest");
    put(&home, SETTINGS_REL, CLAUDE);

    // Act
    let out = aetop(&home, &["uninstall"], "");

    // Assert
    assert_success(&out, "uninstall");
    assert_eq!(text(&out).lines().count(), 1, "{}", text(&out));
    assert_eq!(
        fs::read_to_string(home.join(SETTINGS_REL)).expect("read settings"),
        CLAUDE
    );
}
