// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop hook` as a harness runs it: exit 0 and nothing on stdout or stderr,
//! whatever the input. Every case here stops before the collector would be
//! started, so no process outlives the test.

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
    assert!(!home.join(".config/ae/aetop").exists());
}

#[test]
fn an_event_it_does_not_know_exits_zero_and_prints_nothing() {
    let home = scratch_home("unknown");

    let out = hook(&home, "bogus", "not json", None);

    assert_quiet_success(&out, "unknown event");
}

#[test]
fn a_recent_import_failure_exits_zero_and_prints_nothing() {
    let home = scratch_home("failed");
    let root = home.join(".config/ae/aetop");
    std::fs::create_dir_all(&root).expect("create the data folder");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    std::fs::write(
        root.join("import-failed.json"),
        format!(r#"{{"failed_at":{now},"reason":"copy failed"}}"#),
    )
    .expect("write the record");

    let out = hook(&home, "stop", "not json", None);

    assert_quiet_success(&out, "recent failure");
    assert!(!root.join("usage.db").exists());
}
