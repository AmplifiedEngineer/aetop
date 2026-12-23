// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop setup` and `aetop uninstall`: setup runs each chosen harness's
//! setup, and uninstall puts back what the manifest lists.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use clap::ValueEnum;

use super::consent::{Consent, PromptReader};
use super::manifest::Setup;
use super::SetupContext;
use crate::config;
use crate::harness::{claude_code, codex, registry};
use crate::util::time::{SharedClock, SystemClock};

const NOTHING_TO_UNINSTALL: &str =
    "nothing to uninstall: aetop setup has not changed any harness file";
const UNINSTALLED: &str = "aetop setup is undone";
const MANIFEST_NAME: &str = "setup.json";
const PICK_QUESTION: &str = "Set up which harness: claude, codex or all? [all]";

/// The harnesses `--harness` can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HarnessChoice {
    /// Claude Code only
    Claude,
    /// Codex only
    Codex,
    /// Every harness
    All,
}

impl HarnessChoice {
    fn includes(self, harness_id: &str) -> bool {
        match self {
            Self::Claude => harness_id == claude_code::ID,
            Self::Codex => harness_id == codex::ID,
            Self::All => true,
        }
    }
}

/// What `aetop setup` was asked to do.
pub struct SetupArgs {
    pub harness: Option<HarnessChoice>,
    pub yes: bool,
}

/// The machine setup runs on, handed in so a test can use a scratch home.
pub struct Machine<'a> {
    pub home: &'a Path,
    pub clock: SharedClock,
}

/// Sets up the chosen harnesses and returns the lines to print. A harness
/// that fails is left as it was and named in the error, and the others still
/// run.
pub fn run_setup(
    machine: &Machine<'_>,
    args: &SetupArgs,
    reader: &mut dyn PromptReader,
) -> Result<String, String> {
    let mut consent = if args.yes {
        Consent::Yes
    } else {
        Consent::Ask(reader)
    };
    let choice = match args.harness {
        Some(choice) => choice,
        None => pick_harness(&mut consent)?,
    };
    let mut setup = Setup::open(machine.home, machine.clock.clone())?;
    let mut lines = Vec::new();
    let mut failed = false;
    for harness in registry()
        .iter()
        .filter(|harness| choice.includes(harness.id()))
    {
        let mut ctx = SetupContext {
            setup: &mut setup,
            consent: &mut consent,
        };
        match harness.setup().setup(&mut ctx) {
            Ok(harness_lines) => {
                lines.extend(harness_lines);
                lines.push(format!("set up {}", harness.id()));
            }
            Err(why) => {
                failed = true;
                lines.push(format!("{}: {why}", harness.id()));
            }
        }
    }
    let output = lines.join("\n");
    if failed {
        Err(output)
    } else {
        Ok(output)
    }
}

/// Every harness under `--yes` or an empty answer.
fn pick_harness(consent: &mut Consent<'_>) -> Result<HarnessChoice, String> {
    let Some(typed) = consent.pick(PICK_QUESTION) else {
        return Ok(HarnessChoice::All);
    };
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(HarnessChoice::All);
    }
    HarnessChoice::from_str(typed, true)
        .map_err(|_| format!("{typed:?} is not a harness: choose claude, codex or all"))
}

const RESTORE_FAILED: &str = "aetop kept its manifest because the lines above could not be \
undone: fix them and run aetop uninstall again";

/// Puts back every change in the manifest, prints what stays as it is and
/// deletes the manifest. The backups stay, as the way back when a line says
/// a file could not be restored. The login token is off from the first step on,
/// so a file that cannot be restored never keeps it readable.
pub fn run_uninstall(home: &Path, clock: SharedClock) -> Result<String, String> {
    // A settings file that cannot be read must not stop the restore.
    let withdrawn = withdraw_token_consent(home);
    let manifest_path = Setup::manifest_path(home);
    if !manifest_path.exists() {
        withdrawn?;
        return Ok(NOTHING_TO_UNINSTALL.to_string());
    }
    let setup = Setup::open(home, clock)?;
    let (mut lines, failures) = setup.restore_reporting_failures();
    lines.extend(setup.remove_created_files());
    if !failures.is_empty() {
        return Err(format!("{}\n{RESTORE_FAILED}", failures.join("\n")));
    }
    std::fs::remove_file(&manifest_path)
        .map_err(|e| format!("failed to delete {MANIFEST_NAME}: {e}"))?;
    withdrawn?;
    lines.push(UNINSTALLED.to_string());
    Ok(lines.join("\n"))
}

/// Forgets the answer to the login token question. Nothing is written when
/// there is none.
fn withdraw_token_consent(home: &Path) -> Result<(), String> {
    if config::stored_strict(home, config::TOKEN_FETCH_KEY)?.is_none() {
        return Ok(());
    }
    config::update(home, |doc| {
        config::remove(doc, config::TOKEN_FETCH_KEY);
        Ok(())
    })
}

/// Asks on stderr and reads one line of stdin. A closed stdin answers `n`, so
/// a question nobody can answer never grants consent.
struct StdinReader;

const NO_ANSWER: &str = "n";

impl PromptReader for StdinReader {
    fn read_answer(&mut self, question: &str) -> String {
        eprint!("{question} ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(read) if read > 0 => line,
            _ => NO_ANSWER.to_string(),
        }
    }
}

/// `aetop setup` on this machine, with stdin for the questions.
pub fn setup_from_command_line(
    home: &Path,
    harness: Option<HarnessChoice>,
    yes: bool,
) -> Result<String, String> {
    let machine = Machine {
        home,
        clock: Arc::new(SystemClock),
    };
    let mut out = run_setup(&machine, &SetupArgs { harness, yes }, &mut StdinReader)?;
    let search = std::env::var_os("PATH").unwrap_or_default();
    if !on_path(crate::program::NAME, &search) {
        out.push('\n');
        out.push_str(NOT_ON_PATH);
    }
    Ok(out)
}

const NOT_ON_PATH: &str =
    "aetop is not on PATH, so the hooks cannot run it: add its folder to PATH";

/// Whether a file called `program` is in one of the folders of `search`.
fn on_path(program: &str, search: &std::ffi::OsStr) -> bool {
    std::env::split_paths(search).any(|dir| dir.join(program).is_file())
}

/// `aetop uninstall` on this machine.
pub fn uninstall_from_command_line(home: &Path) -> Result<String, String> {
    run_uninstall(home, Arc::new(SystemClock))
}

#[cfg(test)]
mod tests;
