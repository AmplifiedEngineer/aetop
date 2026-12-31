// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The login service that keeps `aetop collect` running, so the store is
//! current before the dashboard opens.
//!
//! macOS gets a launchd agent, Linux a systemd user unit and Windows a value
//! under the user's `Run` registry key, which needs no admin rights. Windows
//! starts it at login only and does not restart it. The others run the
//! collector with no idle limit and restart it after any exit. Both carry the
//! PATH of the shell that ran setup, because a login service gets a bare one
//! that does not reach `claude`, which the limits probe runs. A collector
//! that finds another one holding the lock exits at once, and the restart
//! delay keeps that from spinning.

use crate::util::atomic::{ensure_private_dir, write_atomic_private};
use crate::util::command::{CommandRunner, CommandSpec};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The launchd label and the base name of both service files.
pub const LABEL: &str = "com.amplifiedengineer.aetop";
const UNIT_NAME: &str = "aetop.service";
const LAUNCHCTL: &str = "launchctl";
const SYSTEMCTL: &str = "systemctl";
const USER_FLAG: &str = "--user";
const REG: &str = "reg";
/// The per-user key whose values Windows runs at login.
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "aetop";
/// The `collect` options of the login service, on every system.
const SERVICE_OPTIONS: [&str; 3] = ["--idle-seconds", "0", "--wait"];
/// Makes `collect` start a detached copy of itself and return.
pub const DETACH_FLAG: &str = "--detach";
/// Seconds between a collector's exit and its restart.
const RESTART_SECS: u32 = 30;
const LOG_FILE: &str = "collector.log";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Launchd,
    Systemd,
    RunKey,
}

/// What `install` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// The service file was written and the service started.
    Started(PathBuf),
    /// The file already held this text, and the service was started again.
    Unchanged(PathBuf),
    /// This machine cannot run the service; the reason is for the user.
    Skipped(String),
}

/// The service file's folder below the home folder, by kind.
pub fn unit_path(home: &Path, kind: Kind) -> PathBuf {
    match kind {
        Kind::Launchd => home
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LABEL}.plist")),
        Kind::Systemd => home
            .join(".config")
            .join("systemd")
            .join("user")
            .join(UNIT_NAME),
        Kind::RunKey => PathBuf::from(format!(r"{RUN_KEY}\{RUN_VALUE}")),
    }
}

/// The command line the `Run` value holds. It detaches, so no console
/// window stays open for the collector.
pub fn run_key_command(exe: &Path) -> String {
    let options = SERVICE_OPTIONS.join(" ");
    format!("\"{}\" collect {options} {DETACH_FLAG}", exe.display())
}

/// Sets the `Run` value and starts the collector now. `Unchanged` when the
/// value already held this command.
fn install_run_key<R: CommandRunner>(exe: &Path, runner: &R) -> Result<Installed, String> {
    let path = unit_path(Path::new(""), Kind::RunKey);
    let command = run_key_command(exe);
    let unchanged = run(runner, REG, &["query", RUN_KEY, "/v", RUN_VALUE])
        .is_ok_and(|out| out.contains(&command));
    let set = [
        "add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &command, "/f",
    ];
    run(runner, REG, &set)?;
    let exe_text = exe.to_string_lossy();
    let mut start = vec!["collect"];
    start.extend(SERVICE_OPTIONS);
    start.push(DETACH_FLAG);
    run(runner, &exe_text, &start)?;
    Ok(if unchanged {
        Installed::Unchanged(path)
    } else {
        Installed::Started(path)
    })
}

/// The absolute folders of `search`, each once, as a PATH value.
fn service_path(search: &OsStr) -> String {
    let mut folders: Vec<String> = Vec::new();
    for folder in std::env::split_paths(search).filter(|folder| folder.is_absolute()) {
        let folder = folder.to_string_lossy().into_owned();
        if !folder.contains(char::is_control) && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders.join(":")
}

/// The text of the launchd agent.
pub fn render_plist(exe: &Path, log: &Path, search: &OsStr) -> String {
    let (exe, log) = (xml(&exe.to_string_lossy()), xml(&log.to_string_lossy()));
    let path = xml(&service_path(search));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>collect</string>
    <string>--idle-seconds</string>
    <string>0</string>
    <string>--wait</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ThrottleInterval</key>
  <integer>{RESTART_SECS}</integer>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    )
}

/// The text of the systemd user unit. Systemd splits `ExecStart` on spaces,
/// so a path with a space is quoted, and reads `%` and a backslash as escapes.
pub fn render_unit(exe: &Path, search: &OsStr) -> String {
    let path = service_path(search)
        .replace('\\', r"\\")
        .replace('"', r#"\""#)
        .replace('%', "%%");
    let exe = exe.to_string_lossy();
    let exe = if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe.into_owned()
    };
    format!(
        "[Unit]\nDescription=AE Agent Budget Dashboard collector\n\n[Service]\nEnvironment=\"PATH={path}\"\nExecStart={exe} collect --idle-seconds 0 --wait\nRestart=always\nRestartSec={RESTART_SECS}\n\n[Install]\nWantedBy=default.target\n"
    )
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn run<R: CommandRunner>(runner: &R, program: &str, args: &[&str]) -> Result<String, String> {
    let spec = CommandSpec {
        program: PathBuf::from(program),
        args: args.iter().map(|a| (*a).to_string()).collect(),
        env: Vec::new(),
        cwd: None,
        timeout: COMMAND_TIMEOUT,
        input: None,
    };
    match runner.run(&spec) {
        Ok(out) if out.success => Ok(out.stdout),
        Ok(_) => Err(format!("`{program} {}` failed", args.join(" "))),
        Err(e) => Err(format!("`{program}`: {e}")),
    }
}

/// The service manager of this machine, or why there is none.
pub fn detect<R: CommandRunner>(runner: &R) -> Result<Kind, String> {
    if cfg!(target_os = "macos") {
        return Ok(Kind::Launchd);
    }
    if cfg!(target_os = "linux") {
        return run(runner, SYSTEMCTL, &[USER_FLAG, "show-environment"])
            .map(|_| Kind::Systemd)
            .map_err(|_| "no systemd user session on this machine".to_string());
    }
    if cfg!(windows) {
        return Ok(Kind::RunKey);
    }
    Err("background service is not supported on this system".to_string())
}

fn launchd_target<R: CommandRunner>(runner: &R) -> Result<String, String> {
    let uid = run(runner, "id", &["-u"])?;
    Ok(format!("gui/{}", uid.trim()))
}

/// Writes the service file and starts the service.
pub fn install<R: CommandRunner>(
    home: &Path,
    exe: &Path,
    search: &OsStr,
    runner: &R,
) -> Result<Installed, String> {
    let kind = match detect(runner) {
        Ok(kind) => kind,
        Err(reason) => return Ok(Installed::Skipped(reason)),
    };
    if kind == Kind::RunKey {
        return install_run_key(exe, runner);
    }
    let path = unit_path(home, kind);
    let text = match kind {
        Kind::Launchd => render_plist(
            exe,
            &crate::util::paths::root_from(home).join(LOG_FILE),
            search,
        ),
        Kind::Systemd | Kind::RunKey => render_unit(exe, search),
    };
    let unchanged = std::fs::read_to_string(&path).is_ok_and(|old| old == text);
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    }
    ensure_private_dir(&crate::util::paths::root_from(home)).map_err(|e| e.to_string())?;
    write_atomic_private(&path, &text)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    activate(kind, &path, unchanged, runner)?;
    Ok(if unchanged {
        Installed::Unchanged(path)
    } else {
        Installed::Started(path)
    })
}

fn activate<R: CommandRunner>(
    kind: Kind,
    path: &Path,
    unchanged: bool,
    runner: &R,
) -> Result<(), String> {
    match kind {
        Kind::Launchd => {
            let target = launchd_target(runner)?;
            // A loaded copy is replaced; none loaded is not an error.
            let _ = run(
                runner,
                LAUNCHCTL,
                &["bootout", &format!("{target}/{LABEL}")],
            );
            run(
                runner,
                LAUNCHCTL,
                &["bootstrap", &target, &path.to_string_lossy()],
            )
            .map(drop)
        }
        Kind::Systemd => {
            run(runner, SYSTEMCTL, &[USER_FLAG, "daemon-reload"])?;
            run(
                runner,
                SYSTEMCTL,
                &[USER_FLAG, "enable", "--now", UNIT_NAME],
            )?;
            if !unchanged {
                run(runner, SYSTEMCTL, &[USER_FLAG, "restart", UNIT_NAME])?;
            }
            Ok(())
        }
        Kind::RunKey => Ok(()),
    }
}

/// Stops the service and removes its file. A service that is not there is
/// not an error. Returns the lines to show.
pub fn uninstall<R: CommandRunner>(home: &Path, kind: Kind, runner: &R) -> Vec<String> {
    let path = unit_path(home, kind);
    let mut lines = Vec::new();
    if kind == Kind::RunKey {
        let paths = crate::run::Paths::from_home(home);
        let _ = crate::daemon::stop(&paths, COMMAND_TIMEOUT, true);
        if run(runner, REG, &["delete", RUN_KEY, "/v", RUN_VALUE, "/f"]).is_ok() {
            lines.push(format!("removed the background service {}", path.display()));
        }
        return lines;
    }
    match kind {
        Kind::Launchd => {
            if let Ok(target) = launchd_target(runner) {
                let _ = run(
                    runner,
                    LAUNCHCTL,
                    &["bootout", &format!("{target}/{LABEL}")],
                );
            }
        }
        Kind::Systemd => {
            let _ = run(
                runner,
                SYSTEMCTL,
                &[USER_FLAG, "disable", "--now", UNIT_NAME],
            );
        }
        Kind::RunKey => {}
    }
    match std::fs::remove_file(&path) {
        Ok(()) => lines.push(format!("removed the background service {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => lines.push(format!("could not remove {}: {e}", path.display())),
    }
    if kind == Kind::Systemd {
        let _ = run(runner, SYSTEMCTL, &[USER_FLAG, "daemon-reload"]);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::command::{Output, RunError};
    use std::sync::Mutex;

    const SEARCH: &str = "/opt/homebrew/bin:/usr/bin";

    /// Records each command and answers success, or a failure for one program.
    struct Fake {
        seen: Mutex<Vec<String>>,
        fail: Option<&'static str>,
    }

    impl Fake {
        fn new(fail: Option<&'static str>) -> Self {
            Self {
                seen: Mutex::new(Vec::new()),
                fail,
            }
        }

        fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl CommandRunner for Fake {
        fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
            let line = format!("{} {}", spec.program.display(), spec.args.join(" "));
            self.seen.lock().unwrap().push(line.clone());
            let success = !self.fail.is_some_and(|f| line.starts_with(f));
            Ok(Output {
                success,
                stdout: "501\n".to_string(),
            })
        }
    }

    #[test]
    fn the_run_value_detaches_a_collector_that_runs_forever() {
        let exe = Path::new(r"C:\Users\a b\aetop.exe");

        assert_eq!(
            run_key_command(exe),
            r#""C:\Users\a b\aetop.exe" collect --idle-seconds 0 --wait --detach"#
        );
    }

    #[test]
    fn the_run_value_is_set_then_the_collector_starts() {
        let exe = Path::new("aetop.exe");
        let fake = Fake::new(None);

        let first = install_run_key(exe, &fake).unwrap();

        let seen = fake.seen();
        assert!(
            seen[1].starts_with(&format!("reg add {RUN_KEY} /v aetop")),
            "{seen:?}"
        );
        assert_eq!(
            seen[2],
            "aetop.exe collect --idle-seconds 0 --wait --detach"
        );
        assert!(matches!(first, Installed::Started(_)), "{first:?}");
    }

    #[test]
    fn a_run_value_that_cannot_be_set_fails_the_install() {
        let fake = Fake::new(Some("reg add"));

        let result = install_run_key(Path::new("aetop.exe"), &fake);

        assert!(result.is_err(), "{result:?}");
        assert_eq!(fake.seen().len(), 2);
    }

    #[test]
    fn the_plist_runs_the_collector_forever_and_restarts_it() {
        let text = render_plist(
            Path::new("/opt/bin/aetop"),
            Path::new("/h/.ae/aetop/c.log"),
            OsStr::new(SEARCH),
        );
        assert!(text.contains("<string>/opt/bin/aetop</string>"));
        assert!(text.contains("<string>--idle-seconds</string>\n    <string>0</string>"));
        assert!(text.contains("<string>--wait</string>"));
        assert!(text.contains("<key>KeepAlive</key>\n  <true/>"));
        assert!(text.contains("<integer>30</integer>"));
    }

    #[cfg(unix)]
    #[test]
    fn both_service_files_carry_the_absolute_folders_of_the_search_path_once() {
        let search = OsStr::new("/opt/homebrew/bin:relative::/usr/bin:/opt/homebrew/bin");
        let plist = render_plist(Path::new("/a"), Path::new("/log"), search);
        let unit = render_unit(Path::new("/a"), search);

        assert!(plist.contains("<key>PATH</key>\n    <string>/opt/homebrew/bin:/usr/bin</string>"));
        assert!(unit.contains("Environment=\"PATH=/opt/homebrew/bin:/usr/bin\"\n"));
    }

    #[cfg(unix)]
    #[test]
    fn a_search_path_with_unit_escapes_is_escaped() {
        let unit = render_unit(Path::new("/a"), OsStr::new(r#"/50%/a"b\c"#));

        assert!(
            unit.contains(r#"Environment="PATH=/50%%/a\"b\\c""#),
            "{unit}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_with_markup_characters_is_escaped_in_the_plist() {
        let text = render_plist(
            Path::new("/a&b/<aetop>"),
            Path::new("/log"),
            OsStr::new("/x&y"),
        );
        assert!(text.contains("/a&amp;b/&lt;aetop&gt;"));
        assert!(text.contains("<string>/x&amp;y</string>"));
    }

    #[test]
    fn the_unit_runs_the_collector_forever_and_restarts_it() {
        let text = render_unit(Path::new("/opt/bin/aetop"), OsStr::new(SEARCH));
        assert!(text.contains("ExecStart=/opt/bin/aetop collect --idle-seconds 0 --wait"));
        assert!(text.contains("Restart=always"));
        assert!(text.contains("WantedBy=default.target"));
        let spaced = render_unit(Path::new("/My Apps/aetop"), OsStr::new(SEARCH));
        assert!(spaced.contains("ExecStart=\"/My Apps/aetop\" collect"));
    }

    #[test]
    fn the_service_file_lives_where_the_manager_looks() {
        let home = Path::new("/h");
        assert_eq!(
            unit_path(home, Kind::Launchd),
            Path::new("/h/Library/LaunchAgents/com.amplifiedengineer.aetop.plist")
        );
        assert_eq!(
            unit_path(home, Kind::Systemd),
            Path::new("/h/.config/systemd/user/aetop.service")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn install_writes_the_agent_and_loads_it_then_uninstall_removes_both() {
        let home = crate::util::scratch_dir("service-launchd");
        let fake = Fake::new(None);

        let installed = install(
            &home,
            Path::new("/opt/bin/aetop"),
            OsStr::new(SEARCH),
            &fake,
        )
        .unwrap();
        let path = unit_path(&home, Kind::Launchd);
        let again = install(
            &home,
            Path::new("/opt/bin/aetop"),
            OsStr::new(SEARCH),
            &fake,
        )
        .unwrap();
        let removed = uninstall(&home, Kind::Launchd, &fake);

        assert_eq!(installed, Installed::Started(path.clone()));
        assert_eq!(again, Installed::Unchanged(path.clone()));
        assert!(!path.exists());
        assert_eq!(removed.len(), 1);
        let seen = fake.seen();
        assert!(seen
            .iter()
            .any(|l| l == &format!("launchctl bootstrap gui/501 {}", path.display())));
        assert!(seen
            .iter()
            .any(|l| l == &format!("launchctl bootout gui/501/{LABEL}")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_host_without_a_user_session_skips_the_service() {
        let home = crate::util::scratch_dir("service-nosession");
        let fake = Fake::new(Some("systemctl --user show-environment"));

        let outcome = install(
            &home,
            Path::new("/opt/bin/aetop"),
            OsStr::new(SEARCH),
            &fake,
        )
        .unwrap();

        assert_eq!(
            outcome,
            Installed::Skipped("no systemd user session on this machine".to_string())
        );
        assert!(!unit_path(&home, Kind::Systemd).exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn install_enables_the_unit_and_uninstall_disables_it() {
        let home = crate::util::scratch_dir("service-systemd");
        let fake = Fake::new(None);

        install(
            &home,
            Path::new("/opt/bin/aetop"),
            OsStr::new(SEARCH),
            &fake,
        )
        .unwrap();
        let removed = uninstall(&home, Kind::Systemd, &fake);

        let seen = fake.seen();
        assert!(seen.contains(&"systemctl --user enable --now aetop.service".to_string()));
        assert!(seen.contains(&"systemctl --user disable --now aetop.service".to_string()));
        assert_eq!(removed.len(), 1);
    }
}
