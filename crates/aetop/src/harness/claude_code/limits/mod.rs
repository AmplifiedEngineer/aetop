// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Claude Code's plan windows: the login token, the `/usage` probe and the
//! rate limits file.

pub mod file;
pub mod probe;
pub mod token;
pub mod usage_text;

use crate::http::SchemePolicy;
use crate::limits::source::LimitsSource;
use crate::run::Paths;
use crate::util::command::CommandRunner;
use std::path::Path;

/// The folder the probe runs in, under the usage database's folder.
const PROBE_DIR: &str = "limits-probe";
/// The environment variable holding the macOS user name, which is the account
/// of the Keychain item.
const USER_VAR: &str = "USER";

/// Where Claude Code's limits come from, in the order to try them.
pub fn sources(
    paths: &Paths,
    runner: impl CommandRunner + Clone + 'static,
) -> Vec<Box<dyn LimitsSource>> {
    sources_for(
        paths,
        runner,
        token::Platform::current(),
        std::env::var(USER_VAR).ok(),
    )
}

fn sources_for(
    paths: &Paths,
    runner: impl CommandRunner + Clone + 'static,
    platform: token::Platform,
    user: Option<String>,
) -> Vec<Box<dyn LimitsSource>> {
    let data_dir = paths.db.parent().unwrap_or_else(|| Path::new("."));
    let token = token::UsageClient::new(
        SchemePolicy::HttpsOnly,
        token::ANTHROPIC_BASE_URL,
        token::FETCH_TIMEOUT,
    )
    .ok()
    .map(|client| {
        Box::new(token::TokenSource::new(
            runner.clone(),
            paths.home.clone(),
            platform,
            user,
            client,
        )) as Box<dyn LimitsSource>
    });
    let rest: Vec<Box<dyn LimitsSource>> = vec![
        Box::new(probe::UsageProbe::new(
            runner,
            crate::config::claude_command(&paths.home),
            data_dir.join(PROBE_DIR),
            probe::PROBE_TIMEOUT,
        )),
        Box::new(file::RateLimitsFile::new(crate::util::paths::shared_dir(
            &paths.home,
        ))),
    ];
    token.into_iter().chain(rest).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::store::Source;
    use crate::util::command::{FakeRunner, RunError};
    use crate::util::time::FakeClock;
    use serde_json::json;
    use std::path::PathBuf;

    const NOW: i64 = 1_797_001_200;

    const USER: &str = "tester";
    const SECURITY: &str = "/usr/bin/security";

    #[test]
    fn the_token_is_tried_before_the_probe_and_the_probe_before_the_file() {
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
        crate::config::write_key(&paths.home, crate::config::TOKEN_FETCH_KEY, &json!(true))
            .unwrap();
        let rows: Vec<Vec<_>> = sources_for(
            &paths,
            runner.clone(),
            token::Platform::MacOs,
            Some(USER.to_string()),
        )
        .iter()
        .map(|source| source.read(clock.as_ref()))
        .collect();

        // Assert
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_empty());
        assert!(rows[1].is_empty());
        assert!(rows[2].iter().all(|row| row.source == Source::File));
        let programs: Vec<_> = runner.calls().into_iter().map(|c| c.program).collect();
        assert_eq!(
            programs,
            [
                PathBuf::from(SECURITY),
                PathBuf::from("/opt/claude/bin/claude")
            ]
        );
    }

    #[test]
    fn the_token_source_stays_off_until_token_fetch_is_true() {
        // Arrange
        let paths = crate::util::scratch_paths("claude-sources-off");
        let runner = FakeRunner::answering(Err(RunError::NotFound));
        let clock = FakeClock::at(NOW);

        // Act
        for source in sources_for(
            &paths,
            runner.clone(),
            token::Platform::MacOs,
            Some(USER.to_string()),
        ) {
            source.read(clock.as_ref());
        }

        // Assert
        assert!(runner
            .calls()
            .iter()
            .all(|call| call.program.as_os_str() != SECURITY));
    }
}
