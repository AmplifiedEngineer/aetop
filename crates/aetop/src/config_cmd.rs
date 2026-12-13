// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop config get|set|list`: read and change the `usage.*` settings.

use crate::config;
use clap::Subcommand;
use serde_json::Value;
use std::path::Path;

/// The `config` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum ConfigCommand {
    /// Print the value of a setting, or its default when none is stored
    Get {
        /// A usage key, such as `usage.theme`
        key: String,
    },
    /// Store a setting
    ///
    /// The value is read as JSON when it parses (`true`, `200`), else as text.
    Set {
        /// A usage key, such as `usage.theme`
        key: String,
        /// The new value
        value: String,
    },
    /// Print every setting with its value
    List,
}

/// Runs `command` for the user at `home` and returns the text to print.
pub fn run(home: &Path, command: &ConfigCommand) -> Result<String, String> {
    match command {
        ConfigCommand::Get { key } => value_of(home, key).map(|v| show(&v)),
        ConfigCommand::Set { key, value } => {
            let value = serde_json::from_str(value).unwrap_or_else(|_| Value::from(value.as_str()));
            config::save_app(home, key, &value)?;
            Ok(format!("{key}={}", show(&value)))
        }
        ConfigCommand::List => config::KEYS
            .iter()
            .map(|key| Ok(format!("{key}={}", show(&value_of(home, key)?))))
            .collect::<Result<Vec<_>, String>>()
            .map(|lines| lines.join("\n")),
    }
}

fn value_of(home: &Path, key: &str) -> Result<Value, String> {
    config::resolve(home, key).ok_or_else(|| format!("{key} is not a usage key"))
}

/// Text as it is, anything else as JSON.
fn show(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(home: &Path, key: &str) -> Result<String, String> {
        run(home, &ConfigCommand::Get { key: key.into() })
    }

    fn set(home: &Path, key: &str, value: &str) -> Result<String, String> {
        run(
            home,
            &ConfigCommand::Set {
                key: key.into(),
                value: value.into(),
            },
        )
    }

    #[test]
    fn get_prints_the_default_when_nothing_is_stored() {
        // Arrange
        let home = crate::util::scratch_dir("cmd-get-default");

        // Act
        let out = get(&home, "usage.weekStart");

        // Assert
        assert_eq!(out, Ok("monday".to_string()));
    }

    #[test]
    fn set_then_get_round_trips_text_numbers_and_booleans() {
        // Arrange
        let home = crate::util::scratch_dir("cmd-roundtrip");

        // Act
        set(&home, "usage.theme", "dark").unwrap();
        set(&home, "usage.budget.monthlyUsd", "200").unwrap();
        set(&home, "usage.maskAccount", "true").unwrap();

        // Assert
        assert_eq!(get(&home, "usage.theme"), Ok("dark".to_string()));
        assert_eq!(get(&home, "usage.budget.monthlyUsd"), Ok("200".to_string()));
        assert_eq!(get(&home, "usage.maskAccount"), Ok("true".to_string()));
    }

    #[test]
    fn set_refuses_an_invalid_value_and_an_unknown_key() {
        // Arrange
        let home = crate::util::scratch_dir("cmd-refuse");

        // Act
        let bad_value = set(&home, "usage.theme", "neon");
        let bad_key = set(&home, "models.default", "opus");
        let get_bad_key = get(&home, "models.default");

        // Assert
        assert!(bad_value.is_err_and(|e| e.contains("valid values are")));
        assert!(bad_key.is_err_and(|e| e.contains("not a usage key")));
        assert!(get_bad_key.is_err_and(|e| e.contains("not a usage key")));
        assert!(!crate::config::root(&home).join("config.json").exists());
    }

    #[test]
    fn list_prints_every_key_with_its_value_in_order() {
        // Arrange
        let home = crate::util::scratch_dir("cmd-list");
        set(&home, "usage.theme", "mono").unwrap();

        // Act
        let out = run(&home, &ConfigCommand::List).unwrap();

        // Assert
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), crate::config::KEYS.len());
        assert_eq!(lines[0], "usage.theme=mono");
        assert!(lines.contains(&"usage.weekStart=monday"));
    }
}
