// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The program name and the command lines user facing messages name.

/// The program name in user facing messages.
pub const NAME: &str = "aetop";

/// What to do when telemetry points at the collector and none runs.
pub const START_HINT: &str = "aetop collector ensure";

/// The command that sets up telemetry.
pub const SETUP_COMMAND: &str = "aetop setup";

/// The command line a user runs for `args`, for messages. `args` always
/// starts with `usage`, which the program does not need: `usage --summary`
/// becomes `aetop --summary`.
pub fn command(args: &str) -> String {
    let rest = args.strip_prefix("usage").unwrap_or(args).trim_start();
    if rest.is_empty() {
        NAME.to_string()
    } else {
        format!("{NAME} {rest}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_drops_the_usage_word() {
        assert_eq!(command("usage --summary"), "aetop --summary");
        assert_eq!(command("usage"), "aetop");
        assert_eq!(command("usage collect"), "aetop collect");
    }
}
