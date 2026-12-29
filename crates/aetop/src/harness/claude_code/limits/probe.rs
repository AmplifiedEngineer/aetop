// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Claude Code's `/usage` command run as a child process: no model call, no
//! transcript, and no login token handled by aetop.

use super::usage_text;
use crate::harness::claude_code::ID;
use crate::hook::{PROBE_ON, PROBE_VAR};
use crate::limits::source::LimitsSource;
use crate::limits::store::{LimitRow, Source};
use crate::util::atomic::ensure_private_dir;
use crate::util::command::{CommandRunner, CommandSpec};
use crate::util::time::Clock;
use std::path::PathBuf;
use std::time::Duration;

/// How long the probe may run. A run takes about three seconds.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

const DEFAULT_COMMAND: &str = "claude";
const PROBE_FIX: &str =
    "Run `aetop setup` from a terminal where `claude` runs, or set limits.claude.command.";
/// Hooks are off because user-level hooks would run even from an empty folder,
/// and telemetry is off so the run never counts as Claude Code activity.
const USAGE_ARGS: [&str; 7] = [
    "-p",
    "/usage",
    "--output-format",
    "json",
    "--no-session-persistence",
    "--settings",
    r#"{"disableAllHooks":true,"env":{"CLAUDE_CODE_ENABLE_TELEMETRY":"0"}}"#,
];

pub struct UsageProbe<R> {
    runner: R,
    /// `limits.claude.command` when set, else `claude` from the search path.
    command: Option<PathBuf>,
    /// An empty folder, so no project's settings or hooks load.
    workdir: PathBuf,
    timeout: Duration,
}

impl<R: CommandRunner> UsageProbe<R> {
    pub fn new(runner: R, command: Option<PathBuf>, workdir: PathBuf, timeout: Duration) -> Self {
        Self {
            runner,
            command,
            workdir,
            timeout,
        }
    }
}

impl<R: CommandRunner> LimitsSource for UsageProbe<R> {
    fn read(&self, clock: &dyn Clock) -> Vec<LimitRow> {
        if ensure_private_dir(&self.workdir).is_err() {
            return Vec::new();
        }
        let spec = CommandSpec {
            program: self
                .command
                .clone()
                .unwrap_or_else(|| PathBuf::from(DEFAULT_COMMAND)),
            args: USAGE_ARGS.iter().map(ToString::to_string).collect(),
            env: vec![(PROBE_VAR.to_string(), PROBE_ON.to_string())],
            cwd: Some(self.workdir.clone()),
            timeout: self.timeout,
            input: None,
        };
        let output = match self.runner.run(&spec) {
            Ok(output) => output,
            Err(why) => {
                crate::say::notice_once(&format!(
                    "Claude Code's plan limits are not read, `{}`: {why}. {PROBE_FIX}",
                    spec.program.display()
                ));
                return Vec::new();
            }
        };
        if !output.success {
            return Vec::new();
        }
        let now = clock.now_secs();
        usage_text::parse(&output.stdout, now)
            .into_iter()
            .map(|found| LimitRow {
                harness: ID.to_string(),
                window: found.window,
                source: Source::Probe,
                used_percent: found.used_percent,
                resets_at: found.resets_at,
                read_at: now,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::command::{FakeRunner, Output, RunError};
    use crate::util::time::FakeClock;
    use std::sync::Arc;

    const NOW: i64 = 1_797_001_200;
    const HOUR: i64 = 3_600;
    const RECORDED: &str = include_str!("../../../../tests/fixtures/limits/claude-code-usage.json");
    /// Not the production timeout, so a test sees the value is passed on.
    const TEST_TIMEOUT: Duration = Duration::from_secs(7);

    fn probe(
        runner: &Arc<FakeRunner>,
        command: Option<&str>,
        workdir: PathBuf,
    ) -> UsageProbe<Arc<FakeRunner>> {
        UsageProbe::new(
            runner.clone(),
            command.map(PathBuf::from),
            workdir,
            TEST_TIMEOUT,
        )
    }

    fn workdir(tag: &str) -> PathBuf {
        crate::util::scratch_dir(tag).join("limits-probe")
    }

    #[test]
    fn a_usage_reply_becomes_probe_rows_read_at_the_clock_time() {
        // Arrange
        let runner = FakeRunner::printing(RECORDED);
        let source = probe(&runner, None, workdir("probe-rows"));

        // Act
        let rows = source.read(FakeClock::at(NOW).as_ref());

        // Assert
        let row = |window, used_percent, resets_at| LimitRow {
            harness: "claude-code".to_string(),
            window,
            source: Source::Probe,
            used_percent,
            resets_at,
            read_at: NOW,
        };
        assert_eq!(
            rows,
            vec![
                row(
                    crate::limits::store::Window::FiveHour,
                    42.0,
                    NOW + 3 * HOUR + HOUR / 2
                ),
                row(
                    crate::limits::store::Window::SevenDay,
                    17.0,
                    NOW + 70 * HOUR
                ),
            ]
        );
    }

    #[test]
    fn the_runner_gets_the_hook_free_command_in_an_empty_folder_with_the_test_timeout() {
        // Arrange
        let runner = FakeRunner::printing(RECORDED);
        let dir = workdir("probe-command");
        let source = probe(&runner, None, dir.clone());

        // Act
        source.read(FakeClock::at(NOW).as_ref());

        // Assert
        let calls = runner.calls();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.program, PathBuf::from("claude"));
        assert_eq!(
            call.args,
            [
                "-p",
                "/usage",
                "--output-format",
                "json",
                "--no-session-persistence",
                "--settings",
                r#"{"disableAllHooks":true,"env":{"CLAUDE_CODE_ENABLE_TELEMETRY":"0"}}"#,
            ]
        );
        assert_eq!(call.env, [(PROBE_VAR.to_string(), PROBE_ON.to_string())]);
        assert_eq!(call.cwd.as_deref(), Some(dir.as_path()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(call.timeout, TEST_TIMEOUT);
    }

    #[test]
    fn a_configured_command_replaces_the_name_looked_up_on_the_path() {
        // Arrange
        let runner = FakeRunner::printing(RECORDED);
        let source = probe(
            &runner,
            Some("/opt/claude/bin/claude"),
            workdir("probe-configured"),
        );

        // Act
        source.read(FakeClock::at(NOW).as_ref());

        // Assert
        assert_eq!(
            runner.calls()[0].program,
            PathBuf::from("/opt/claude/bin/claude")
        );
    }

    #[test]
    fn a_run_that_gives_no_usable_reply_gives_no_row() {
        // Arrange
        let failed = || {
            Ok(Output {
                success: false,
                stdout: RECORDED.to_string(),
            })
        };
        let cases = [
            ("timed out", Err(RunError::TimedOut { reaped: None })),
            ("claude not found", Err(RunError::NotFound)),
            ("could not start", Err(RunError::Io("denied".to_string()))),
            ("non-zero exit", failed()),
            (
                "unreadable text",
                Ok(Output {
                    success: true,
                    stdout: "garbled".to_string(),
                }),
            ),
        ];

        for (name, answer) in cases {
            let runner = FakeRunner::answering(answer);
            let source = probe(&runner, None, workdir("probe-none"));

            // Act
            let rows = source.read(FakeClock::at(NOW).as_ref());

            // Assert
            assert!(rows.is_empty(), "{name}");
        }
    }
}
