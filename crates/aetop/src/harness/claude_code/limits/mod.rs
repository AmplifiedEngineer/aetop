// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Claude Code's plan windows: the `/usage` probe and the rate limits file.
//! aetop handles no login token.

pub mod file;
pub mod probe;
pub mod usage_text;

use crate::limits::source::LimitsSource;
use crate::run::Paths;
use crate::util::command::CommandRunner;
use std::path::Path;

/// The folder the probe runs in, under the usage database's folder.
const PROBE_DIR: &str = "limits-probe";
/// Where Claude Code's limits come from, in the order to try them.
pub fn sources(paths: &Paths, runner: impl CommandRunner + 'static) -> Vec<Box<dyn LimitsSource>> {
    let data_dir = paths.db.parent().unwrap_or_else(|| Path::new("."));
    vec![
        Box::new(probe::UsageProbe::new(
            runner,
            crate::config::claude_command(&paths.home),
            data_dir.join(PROBE_DIR),
            probe::PROBE_TIMEOUT,
        )),
        Box::new(file::RateLimitsFile::new(crate::util::paths::shared_dir(
            &paths.home,
        ))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::store::Source;
    use crate::util::command::{FakeRunner, RunError};
    use crate::util::time::FakeClock;
    use std::path::PathBuf;

    const NOW: i64 = 1_797_001_200;

    #[test]
    fn the_probe_is_tried_before_the_file() {
        // Arrange
        let paths = crate::util::scratch_paths("claude-sources");
        let shared = crate::util::paths::shared_dir(&paths.home);
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(
            shared.join(file::SHARED_FILE),
            include_str!("../../../../tests/fixtures/limits/claude-code-rate-limits.v1.json"),
        )
        .unwrap();
        crate::config::save_app(
            &paths.home,
            "limits.claude.command",
            &serde_json::Value::from("/opt/claude/bin/claude"),
        )
        .unwrap();
        let runner = FakeRunner::answering(Err(RunError::NotFound));
        let clock = FakeClock::at(NOW);

        // Act
        let rows: Vec<Vec<_>> = sources(&paths, runner.clone())
            .iter()
            .map(|source| source.read(clock.as_ref()))
            .collect();

        // Assert
        assert_eq!(rows.len(), 2);
        assert!(rows[0].is_empty());
        assert!(rows[1].iter().all(|row| row.source == Source::File));
        let programs: Vec<_> = runner.calls().into_iter().map(|c| c.program).collect();
        assert_eq!(programs, [PathBuf::from("/opt/claude/bin/claude")]);
    }
}
