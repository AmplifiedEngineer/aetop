// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop hook` as a harness runs it: exit 0 and nothing on stdout or stderr,
//! whatever the input. Every case here is a probe run or an unknown event, which
//! stop before the collector would be started, so no process outlives the test.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

fn scratch_home(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("aetop-hook-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("create home");
    home
}

fn hook(home: &PathBuf, event: &str, stdin: &str, probe: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aetop"));
    command
        .args(["hook", event])
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("AETOP_PROBE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(value) = probe {
        command.env("AETOP_PROBE", value);
    }
    let mut child = command.spawn().expect("run the binary");
    // A hook that stops early closes the pipe, which is fine here.
    let _ = child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes());
    child.wait_with_output().expect("wait for the binary")
}

fn assert_quiet_success(out: &Output, what: &str) {
    assert!(out.status.success(), "{what}: {out:?}");
    assert!(out.stdout.is_empty(), "{what}: stdout {out:?}");
    assert!(out.stderr.is_empty(), "{what}: stderr {out:?}");
}

#[test]
fn a_probe_run_exits_zero_and_prints_nothing() {
    let home = scratch_home("probe");

    let out = hook(&home, "start", r#"{"session_id":"s1"}"#, Some("1"));

    assert_quiet_success(&out, "probe");
    assert!(!home.join(".ae/aetop").exists());
}

#[test]
fn an_event_it_does_not_know_exits_zero_and_prints_nothing() {
    let home = scratch_home("unknown");

    let out = hook(&home, "bogus", "not json", None);

    assert_quiet_success(&out, "unknown event");
}

#[cfg(unix)]
#[test]
fn a_chained_program_gets_every_argument_as_codex_sends_it() {
    // Arrange
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);
    const JSON: &str = r#"{"type":"agent-turn-complete","thread-id":"t1"}"#;
    let home = scratch_home("chain");
    let seen = home.join("seen");
    let partial = home.join("partial");
    let script = r#"out=$1; tmp=$2; shift 2; printf '%s\n' "$@" > "$tmp"; mv "$tmp" "$out""#;

    // Act
    let out = Command::new(env!("CARGO_BIN_EXE_aetop"))
        .args(["hook", "bogus", "--then", "sh", "-c", script, "sh"])
        .args([&seen, &partial])
        .args(["--help", "--", "two words", JSON])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(Stdio::null())
        .output()
        .expect("run the binary");
    let started = std::time::Instant::now();
    while !seen.exists() && started.elapsed() < PATIENCE {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // Assert
    assert_quiet_success(&out, "chain");
    assert_eq!(
        std::fs::read_to_string(&seen).expect("the program ran"),
        format!("--help\n--\ntwo words\n{JSON}\n")
    );
}

#[test]
fn a_chained_program_that_cannot_start_is_no_failure() {
    let home = scratch_home("chain-missing");

    let out = Command::new(env!("CARGO_BIN_EXE_aetop"))
        .args(["hook", "bogus", "--then", "aetop-no-such-program", "{}"])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(Stdio::null())
        .output()
        .expect("run the binary");

    assert_quiet_success(&out, "missing program");
}
