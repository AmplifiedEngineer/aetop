// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Every test runs in a scratch home with scripted answers. None reads or
//! writes a real `~/.claude`, `~/.codex` or `~/.ae`.

use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::collector::{self, State};
use crate::run::Paths;
use crate::setup::manifest::Setup;
use crate::setup::testing::{put, scratch_home, Script};

const CLAUDE: &str = include_str!("../../../tests/fixtures/setup/claude-settings.json");
const CODEX: &str = include_str!("../../../tests/fixtures/setup/codex-config.toml");
const CODEX_WITH_NOTIFY: &str =
    include_str!("../../../tests/fixtures/setup/codex-config-notify.toml");
const SETTINGS_REL: &str = ".claude/settings.json";
const CODEX_REL: &str = ".codex/config.toml";
const CLAUDE_DIR: &str = ".claude";
const CODEX_DIR: &str = ".codex";
const COLLECTOR_PORT: u16 = 47_411;

fn home_with_state(tag: &str) -> PathBuf {
    let home = scratch_home(tag);
    let state = State {
        port: COLLECTOR_PORT,
        token: "aetop-test-token".to_string(),
        ..State::default()
    };
    let path = collector::state_path(&Paths::from_home(&home));
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the data folder");
    fs::write(path, serde_json::to_vec(&state).expect("encode")).expect("write collector.json");
    home
}

fn clock() -> SharedClock {
    crate::util::time::SharedClock::Fixed(1_765_000_000)
}

/// Starts no program: every command fails as if the program were missing.
struct NoPrograms;

impl CommandRunner for NoPrograms {
    fn run(
        &self,
        _spec: &crate::util::command::CommandSpec,
    ) -> Result<crate::util::command::Output, crate::util::command::RunError> {
        Err(crate::util::command::RunError::NotFound)
    }
}

const FAKE_EXE: &str = "/opt/bin/aetop";
const FAKE_SEARCH: &str = "/opt/bin:/usr/bin";

fn setup_with(
    home: &Path,
    harness: Option<HarnessChoice>,
    yes: bool,
    script: &mut Script,
) -> Result<String, String> {
    setup_daemon(home, harness, yes, Some(false), script)
}

fn setup_daemon(
    home: &Path,
    harness: Option<HarnessChoice>,
    yes: bool,
    daemon: Option<bool>,
    script: &mut Script,
) -> Result<String, String> {
    let machine = Machine {
        home,
        clock: clock(),
        runner: &NoPrograms,
        exe: Path::new(FAKE_EXE),
        search: OsStr::new(FAKE_SEARCH),
    };
    run_setup(
        &machine,
        &SetupArgs {
            harness,
            yes,
            daemon,
            keep_telemetry: false,
        },
        script,
    )
}

fn setup_yes(home: &Path, harness: Option<HarnessChoice>) -> Result<String, String> {
    setup_with(home, harness, true, &mut Script::new(&[]))
}

/// Every file below `dir`, relative to it, sorted.
fn files_under(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, found);
            } else if let Ok(rel) = path.strip_prefix(root) {
                found.push(rel.to_string_lossy().into_owned());
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found.sort();
    found
}

fn manifest_files(home: &Path) -> Vec<String> {
    let setup = Setup::open(home, clock()).expect("open the manifest");
    let mut files: Vec<String> = setup
        .manifest()
        .entries
        .iter()
        .map(|e| match &e.change {
            crate::setup::manifest::Change::Value { file, .. }
            | crate::setup::manifest::Change::ArrayElement { file, .. } => file.clone(),
        })
        .collect();
    files.dedup();
    files
}

#[test]
fn harness_claude_touches_only_claude_code_files() {
    // Arrange
    let home = home_with_state("cmd-claude");

    // Act
    let result = setup_yes(&home, Some(HarnessChoice::Claude));

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert!(home.join(SETTINGS_REL).is_file());
    assert!(!home.join(CODEX_DIR).exists());
    assert_eq!(manifest_files(&home), ["~/.claude/settings.json"]);
}

#[test]
fn harness_codex_touches_only_codex_files() {
    // Arrange
    let home = home_with_state("cmd-codex");

    // Act
    let result = setup_yes(&home, Some(HarnessChoice::Codex));

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert!(home.join(CODEX_REL).is_file());
    assert!(!home.join(CLAUDE_DIR).exists());
    assert_eq!(manifest_files(&home), ["~/.codex/config.toml"]);
}

#[test]
fn harness_all_touches_both() {
    // Arrange
    let home = home_with_state("cmd-all");

    // Act
    let result = setup_yes(&home, Some(HarnessChoice::All));

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert!(home.join(SETTINGS_REL).is_file());
    assert!(home.join(CODEX_REL).is_file());
}

#[test]
fn a_scripted_pick_chooses_the_harness_and_is_asked_once() {
    for (typed, claude, codex) in [
        ("codex", false, true),
        ("claude", true, false),
        ("ALL", true, true),
        ("", true, true),
    ] {
        // Arrange
        let home = home_with_state("cmd-pick");
        let mut script = Script::new(&[typed, "y", "y"]);

        // Act
        let result = setup_with(&home, None, false, &mut script);

        // Assert
        assert!(result.is_ok(), "{typed:?}: {result:?}");
        assert_eq!(home.join(SETTINGS_REL).is_file(), claude, "{typed:?}");
        assert_eq!(home.join(CODEX_REL).is_file(), codex, "{typed:?}");
        let picks = script
            .asked
            .iter()
            .filter(|q| q.contains("harness"))
            .count();
        assert_eq!(picks, 1, "{typed:?}: {:?}", script.asked);
    }
}

#[test]
fn a_pick_that_names_no_harness_is_an_error_and_changes_nothing() {
    // Arrange
    let home = home_with_state("cmd-pick-bad");
    let before = files_under(&home);
    let mut script = Script::new(&["claud"]);

    // Act
    let result = setup_with(&home, None, false, &mut script);

    // Assert
    let message = result.expect_err("an unknown harness is refused");
    assert!(message.contains("claud"), "{message}");
    assert_eq!(files_under(&home), before);
}

#[test]
fn yes_asks_nothing_and_sets_up_every_harness() {
    // Arrange
    let home = home_with_state("cmd-yes");
    let mut script = Script::new(&[]);

    // Act
    let result = setup_with(&home, None, true, &mut script);

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert!(script.asked.is_empty(), "{:?}", script.asked);
    assert!(home.join(SETTINGS_REL).is_file());
    assert!(home.join(CODEX_REL).is_file());
}

#[test]
fn a_harness_flag_skips_the_pick() {
    // Arrange
    let home = home_with_state("cmd-flag-no-pick");
    let mut script = Script::new(&[]);

    // Act
    let result = setup_with(&home, Some(HarnessChoice::Codex), false, &mut script);

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert!(script.asked.is_empty(), "{:?}", script.asked);
}

#[test]
fn uninstall_with_no_manifest_prints_one_line_and_changes_nothing() {
    // Arrange
    let home = scratch_home("cmd-no-manifest");
    put(&home, SETTINGS_REL, CLAUDE);
    let before = files_under(&home);

    // Act
    let result = run_uninstall(&home, clock(), &NoPrograms);

    // Assert
    let output = result.expect("uninstall succeeds");
    assert_eq!(output.lines().count(), 1, "{output}");
    assert_eq!(files_under(&home), before);
    assert!(!Setup::manifest_path(&home).exists());
}

#[test]
fn uninstall_deletes_a_file_that_setup_created_and_its_empty_folder() {
    // Arrange
    let home = home_with_state("cmd-created");
    setup_yes(&home, None).expect("setup");
    assert!(home.join(SETTINGS_REL).is_file());

    // Act
    let result = run_uninstall(&home, clock(), &NoPrograms);

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert!(!home.join(SETTINGS_REL).exists());
    assert!(!home.join(CODEX_REL).exists());
    assert!(!home.join(CLAUDE_DIR).exists());
    assert!(!home.join(CODEX_DIR).exists());
    assert!(!Setup::manifest_path(&home).exists());
}

#[test]
fn uninstall_keeps_a_file_that_setup_created_when_the_user_added_to_it() {
    // Arrange
    let home = home_with_state("cmd-created-then-edited");
    setup_yes(&home, Some(HarnessChoice::Codex)).expect("setup");
    let path = home.join(CODEX_REL);
    let text = fs::read_to_string(&path).expect("read");
    fs::write(&path, format!("model = \"gpt-5\"\n{text}")).expect("edit");

    // Act
    let result = run_uninstall(&home, clock(), &NoPrograms);

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        fs::read_to_string(&path).expect("read"),
        "model = \"gpt-5\"\n"
    );
}

#[test]
fn uninstall_leaves_an_empty_settings_file_that_existed_before_setup() {
    // Arrange
    let home = home_with_state("cmd-existing-empty");
    put(&home, SETTINGS_REL, "{}\n");
    put(&home, CODEX_REL, "");
    setup_yes(&home, None).expect("setup");

    // Act
    let result = run_uninstall(&home, clock(), &NoPrograms);

    // Assert
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        fs::read_to_string(home.join(SETTINGS_REL)).expect("read"),
        "{}\n"
    );
    assert_eq!(fs::read_to_string(home.join(CODEX_REL)).expect("read"), "");
}

/// One home to set up and undo: the files it starts with and the answers typed.
struct Case {
    name: &'static str,
    settings: &'static str,
    codex: &'static str,
    answers: &'static [&'static str],
}

#[test]
fn uninstall_restores_every_fixture_byte_for_byte() {
    let cases = [
        Case {
            name: "claude endpoint replaced",
            settings: CLAUDE,
            codex: CODEX,
            answers: &["all", "y", "y"],
        },
        Case {
            name: "claude endpoint kept",
            settings: CLAUDE,
            codex: CODEX,
            answers: &["all", "n", "y"],
        },
        Case {
            name: "codex notify chained",
            settings: CLAUDE,
            codex: CODEX_WITH_NOTIFY,
            answers: &["all", "y", "y", "y"],
        },
        Case {
            name: "codex notify kept",
            settings: CLAUDE,
            codex: CODEX_WITH_NOTIFY,
            answers: &["all", "y", "y", "n"],
        },
    ];
    for case in cases {
        // Arrange
        let home = home_with_state("cmd-bytes");
        put(&home, SETTINGS_REL, case.settings);
        put(&home, CODEX_REL, case.codex);
        let mut script = Script::new(case.answers);
        setup_with(&home, None, false, &mut script).expect("setup");

        // Act
        let result = run_uninstall(&home, clock(), &NoPrograms);

        // Assert
        assert!(result.is_ok(), "{}: {result:?}", case.name);
        assert_eq!(
            fs::read_to_string(home.join(SETTINGS_REL)).expect("read"),
            case.settings,
            "{}",
            case.name
        );
        assert_eq!(
            fs::read_to_string(home.join(CODEX_REL)).expect("read"),
            case.codex,
            "{}",
            case.name
        );
    }
}

#[test]
fn uninstall_keeps_the_manifest_and_fails_when_an_entry_cannot_be_restored() {
    // Arrange
    let home = home_with_state("cmd-restore-fails");
    let settings = put(&home, SETTINGS_REL, CLAUDE);
    setup_yes(&home, Some(HarnessChoice::Claude)).expect("setup");
    fs::write(&settings, "{ not json").expect("break the file");

    // Act
    let result = run_uninstall(&home, clock(), &NoPrograms);

    // Assert
    let message = result.expect_err("uninstall fails");
    assert!(message.contains("settings.json"), "{message}");
    assert!(message.contains("run aetop uninstall again"), "{message}");
    assert!(!message.contains(UNINSTALLED), "{message}");
    assert!(Setup::manifest_path(&home).exists());
}

#[test]
fn a_program_is_on_the_path_only_when_one_of_its_folders_holds_it() {
    // Arrange
    let home = scratch_home("on-path");
    put(&home, "bin/aetop", "");
    let search = home.join("bin").into_os_string();

    // Act and Assert
    assert!(on_path("aetop", &search));
    assert!(!on_path("other", &search));
}

/// Answers every command with success and remembers it.
struct Recording(std::sync::Mutex<Vec<String>>);

impl Recording {
    fn new() -> Self {
        Self(std::sync::Mutex::new(Vec::new()))
    }

    fn ran(&self, needle: &str) -> bool {
        self.0.lock().unwrap().iter().any(|l| l.contains(needle))
    }
}

impl CommandRunner for Recording {
    fn run(
        &self,
        spec: &crate::util::command::CommandSpec,
    ) -> Result<crate::util::command::Output, crate::util::command::RunError> {
        self.0.lock().unwrap().push(format!(
            "{} {}",
            spec.program.display(),
            spec.args.join(" ")
        ));
        Ok(crate::util::command::Output {
            success: true,
            stdout: "501\n".to_string(),
        })
    }
}

fn setup_with_runner(
    home: &Path,
    runner: &Recording,
    yes: bool,
    daemon: Option<bool>,
    script: &mut Script,
) -> Result<String, String> {
    let machine = Machine {
        home,
        clock: clock(),
        runner,
        exe: Path::new(FAKE_EXE),
        search: OsStr::new(FAKE_SEARCH),
    };
    run_setup(
        &machine,
        &SetupArgs {
            harness: Some(HarnessChoice::Claude),
            yes,
            daemon,
            keep_telemetry: false,
        },
        script,
    )
}

fn unit_of(home: &Path, runner: &Recording) -> PathBuf {
    service::unit_path(home, service::detect(runner).expect("a service manager"))
}

#[cfg(unix)]
#[test]
fn yes_installs_the_service_and_uninstall_removes_it() {
    // Arrange
    let home = home_with_state("cmd-daemon-yes");
    let runner = Recording::new();

    // Act
    let out = setup_with_runner(&home, &runner, true, None, &mut Script::new(&[])).unwrap();
    let unit = unit_of(&home, &runner);
    let installed = unit.is_file();
    let removed = run_uninstall(&home, clock(), &runner).unwrap();

    // Assert
    assert!(out.contains("background service started"), "{out}");
    assert!(installed);
    assert!(
        removed.contains("removed the background service"),
        "{removed}"
    );
    assert!(!unit.exists());
    assert!(runner.ran("bootout") || runner.ran("disable --now"));
}

#[test]
fn no_daemon_leaves_the_machine_without_a_service() {
    let home = home_with_state("cmd-daemon-no");
    let runner = Recording::new();

    let out = setup_with_runner(&home, &runner, true, Some(false), &mut Script::new(&[])).unwrap();

    assert!(!out.contains("background service"), "{out}");
    assert!(!unit_of(&home, &runner).exists());
    assert!(!runner.ran("bootstrap") && !runner.ran("enable"));
}

#[cfg(unix)]
#[test]
fn a_typed_no_keeps_the_service_off_and_a_typed_yes_turns_it_on() {
    let off_home = home_with_state("cmd-daemon-typed-no");
    let on_home = home_with_state("cmd-daemon-typed-yes");
    let runner = Recording::new();

    setup_with_runner(&off_home, &runner, false, None, &mut Script::new(&["n"])).unwrap();
    setup_with_runner(&on_home, &runner, false, None, &mut Script::new(&["y"])).unwrap();

    assert!(!unit_of(&off_home, &runner).exists());
    assert!(unit_of(&on_home, &runner).is_file());
}

#[test]
fn a_machine_that_cannot_start_the_service_still_finishes_setup() {
    let home = home_with_state("cmd-daemon-fails");
    let machine = Machine {
        home: &home,
        clock: clock(),
        runner: &NoPrograms,
        exe: Path::new(FAKE_EXE),
        search: OsStr::new(FAKE_SEARCH),
    };

    let out = run_setup(
        &machine,
        &SetupArgs {
            harness: Some(HarnessChoice::Claude),
            yes: true,
            daemon: Some(true),
            keep_telemetry: false,
        },
        &mut Script::new(&[]),
    )
    .expect("setup succeeds");

    assert!(out.contains("set up claude"), "{out}");
    assert!(out.contains(crate::setup::RESTART_HINT), "{out}");
    assert!(out.contains("background service"), "{out}");
}
