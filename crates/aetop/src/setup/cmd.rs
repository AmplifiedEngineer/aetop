// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! `aetop setup` and `aetop uninstall`: setup runs each chosen harness's
//! setup, and uninstall puts back what the manifest lists.

use std::io::Write;
use std::path::Path;

use clap::ValueEnum;

use super::consent::{Consent, PromptReader};
use super::manifest::Setup;
use super::SetupContext;
use crate::harness::{claude_code, codex, registry};
use crate::service::{self, Installed};
use crate::util::command::{CommandRunner, ProcessRunner};
use crate::util::time::SharedClock;

const NOTHING_TO_UNINSTALL: &str =
    "nothing to uninstall: aetop setup has not changed any harness file";
const UNINSTALLED: &str = "aetop setup is undone";
const MANIFEST_NAME: &str = "setup.json";
const PICK_QUESTION: &str = "Set up which harness: claude, codex or all? [all]";
const DAEMON_QUESTION: &str =
    "Keep aetop collecting in the background, started at login, so the dashboard opens with current data?";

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
    /// `--daemon` or `--no-daemon`; `None` asks, or takes the `--yes` default.
    pub daemon: Option<bool>,
}

/// The command line's choices, as `setup_from_command_line` takes them.
pub struct SetupFlags {
    pub harness: Option<HarnessChoice>,
    pub yes: bool,
    pub daemon: Option<bool>,
    pub dry_run: bool,
}

/// The machine setup runs on, handed in so a test can use a scratch home and
/// a runner that starts no real program.
pub struct Machine<'a, R: CommandRunner> {
    pub home: &'a Path,
    pub clock: SharedClock,
    pub runner: &'a R,
    /// The program the background service runs.
    pub exe: &'a Path,
}

/// Sets up the chosen harnesses and returns the lines to print. A harness
/// that fails is left as it was and named in the error, and the others still
/// run.
pub fn run_setup<R: CommandRunner>(
    machine: &Machine<'_, R>,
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
    lines.extend(daemon_step(machine, args, &mut consent, &mut setup));
    let output = lines.join("\n");
    if failed {
        Err(output)
    } else {
        Ok(output)
    }
}

/// Sets up one harness with every default answer, which never replaces an
/// endpoint or a program.
pub fn apply_harness(harness_id: &str, setup: &mut Setup) -> Result<Vec<String>, String> {
    let mut consent = Consent::Yes;
    let harness = registry()
        .into_iter()
        .find(|harness| harness.id() == harness_id)
        .ok_or_else(|| format!("{harness_id} is not a harness"))?;
    let mut ctx = SetupContext {
        setup,
        consent: &mut consent,
    };
    harness.setup().setup(&mut ctx)
}

/// What starting the background service came to.
pub enum DaemonResult {
    Started(std::path::PathBuf),
    Skipped(String),
    Failed(String),
}

/// Installs the background service and notes it in the manifest. A machine
/// that cannot run it, or a service that fails to start, is a result for the
/// user and never fails setup.
pub fn install_daemon<R: CommandRunner>(
    machine: &Machine<'_, R>,
    setup: &mut Setup,
) -> (DaemonResult, Option<String>) {
    match service::install(machine.home, machine.exe, machine.runner) {
        Ok(Installed::Started(path) | Installed::Unchanged(path)) => {
            let noted = setup.record_service(service::detect(machine.runner).ok());
            (DaemonResult::Started(path), noted.err())
        }
        Ok(Installed::Skipped(why)) => (DaemonResult::Skipped(why), None),
        Err(why) => (DaemonResult::Failed(why), None),
    }
}

fn daemon_step<R: CommandRunner>(
    machine: &Machine<'_, R>,
    args: &SetupArgs,
    consent: &mut Consent<'_>,
    setup: &mut Setup,
) -> Vec<String> {
    let wanted = args
        .daemon
        .or_else(|| consent.ask(DAEMON_QUESTION, true))
        .unwrap_or(true);
    if !wanted {
        return Vec::new();
    }
    let (result, warning) = install_daemon(machine, setup);
    let mut lines = vec![match result {
        DaemonResult::Started(path) => {
            format!("background service started: {}", path.display())
        }
        DaemonResult::Skipped(why) => format!("background service skipped: {why}"),
        DaemonResult::Failed(why) => format!("background service not started: {why}"),
    }];
    lines.extend(warning);
    lines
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
/// a file could not be restored.
pub fn run_uninstall<R: CommandRunner>(
    home: &Path,
    clock: SharedClock,
    runner: &R,
) -> Result<String, String> {
    let manifest_path = Setup::manifest_path(home);
    if !manifest_path.exists() {
        return Ok(NOTHING_TO_UNINSTALL.to_string());
    }
    let setup = Setup::open(home, clock)?;
    let (mut lines, failures) = setup.restore_reporting_failures();
    lines.extend(setup.remove_created_files());
    if let Some(kind) = setup.manifest().service {
        lines.extend(service::uninstall(home, kind, runner));
    }
    if !failures.is_empty() {
        return Err(format!("{}\n{RESTORE_FAILED}", failures.join("\n")));
    }
    std::fs::remove_file(&manifest_path)
        .map_err(|e| format!("failed to delete {MANIFEST_NAME}: {e}"))?;
    lines.push(UNINSTALLED.to_string());
    Ok(lines.join("\n"))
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
pub fn setup_from_command_line(home: &Path, flags: &SetupFlags) -> Result<String, String> {
    let search = std::env::var_os("PATH").unwrap_or_default();
    let exe = service_exe(&search);
    if flags.dry_run {
        return Ok(dry_run_plan(home, flags, &exe));
    }
    let machine = Machine {
        home,
        clock: crate::util::time::SharedClock::Wall,
        runner: &ProcessRunner,
        exe: &exe,
    };
    let asks_nothing = flags.yes || flags.harness.is_some() || flags.daemon.is_some();
    let mut out = if !asks_nothing && crate::entry::interactive() {
        super::wizard::run(&machine)?
    } else {
        let args = SetupArgs {
            harness: flags.harness,
            yes: flags.yes,
            daemon: flags.daemon,
        };
        run_setup(&machine, &args, &mut StdinReader)?
    };
    if !on_path(crate::program::NAME, &search) {
        out.push('\n');
        out.push_str(NOT_ON_PATH);
    }
    Ok(out)
}

/// The program the service runs: the `aetop` on PATH, which stays put when a
/// package manager upgrades it, else the running program.
fn service_exe(search: &std::ffi::OsStr) -> std::path::PathBuf {
    std::env::split_paths(search)
        .map(|dir| dir.join(crate::program::NAME))
        .find(|candidate| candidate.is_file())
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| std::path::PathBuf::from(crate::program::NAME))
}

/// What `--dry-run` prints: the files each part would change.
fn dry_run_plan(home: &Path, flags: &SetupFlags, exe: &Path) -> String {
    let choice = flags.harness.unwrap_or(HarnessChoice::All);
    let mut lines = vec!["aetop setup --dry-run: nothing is changed on this run.".to_string()];
    if choice.includes(claude_code::ID) {
        lines.push("claude: ~/.claude/settings.json (telemetry settings and session hooks)".into());
    }
    if choice.includes(codex::ID) {
        lines.push("codex: ~/.codex/config.toml (the notify program)".into());
    }
    if flags.daemon.unwrap_or(true) {
        let kind = service::detect(&ProcessRunner);
        match kind {
            Ok(kind) => lines.push(format!(
                "daemon: {} runs {} collect",
                service::unit_path(home, kind).display(),
                exe.display()
            )),
            Err(why) => lines.push(format!("daemon: skipped, {why}")),
        }
    } else {
        lines.push("daemon: off".to_string());
    }
    lines.join("\n")
}

const NOT_ON_PATH: &str =
    "aetop is not on PATH, so the hooks cannot run it: add its folder to PATH";

/// Whether a file called `program` is in one of the folders of `search`.
fn on_path(program: &str, search: &std::ffi::OsStr) -> bool {
    std::env::split_paths(search).any(|dir| dir.join(program).is_file())
}

/// `aetop uninstall` on this machine.
pub fn uninstall_from_command_line(home: &Path) -> Result<String, String> {
    run_uninstall(home, crate::util::time::SharedClock::Wall, &ProcessRunner)
}

#[cfg(test)]
mod tests;
