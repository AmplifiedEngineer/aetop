// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The dashboard on a real pseudo terminal, ended by a signal.

#![cfg(unix)]

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use rustix::process::{kill_process, Pid, Signal};
use rustix::pty::{grantpt, openpt, ptsname, unlockpt, OpenptFlags};
use rustix::termios::{tcsetwinsize, Winsize};

const WAIT: Duration = Duration::from_secs(30);
const ENTER_SCREEN: &str = "\x1b[?1049h";
const LEAVE_SCREEN: &str = "\x1b[?1049l";

struct Dashboard {
    child: Child,
    terminal: File,
    home: PathBuf,
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Dashboard {
    fn open(tag: &str) -> Self {
        let home = std::env::temp_dir().join(format!("aetop-pty-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&terminal).unwrap();
        unlockpt(&terminal).unwrap();
        let name = ptsname(&terminal, Vec::new()).unwrap();
        let screen = OpenOptions::new()
            .read(true)
            .write(true)
            .open(name.to_str().unwrap())
            .unwrap();
        let size = Winsize {
            ws_row: 40,
            ws_col: 120,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        tcsetwinsize(&screen, size).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_aetop"))
            .env("HOME", &home)
            .env("TERM", "xterm-256color")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .stdin(screen.try_clone().unwrap())
            .stdout(screen.try_clone().unwrap())
            .stderr(screen)
            .spawn()
            .unwrap();
        Self {
            child,
            terminal: File::from(terminal),
            home,
        }
    }

    /// Reads the terminal on a thread, because a read blocks while it is quiet.
    fn output(&self) -> Receiver<Vec<u8>> {
        let mut terminal = self.terminal.try_clone().unwrap();
        let (sender, output) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = terminal.read(&mut buffer) {
                if sender.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        output
    }

    fn signal(&self, signal: Signal) {
        let pid = Pid::from_child(&self.child);
        kill_process(pid, signal).unwrap();
    }

    fn ended(&mut self) -> ExitStatus {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the dashboard did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Collects output until it holds `wanted`.
fn read_until(output: &Receiver<Vec<u8>>, wanted: &str) {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(wanted) {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(more) = output.recv_timeout(left) else {
            panic!(
                "{wanted:?} did not come: {:?}",
                String::from_utf8_lossy(&seen)
            );
        };
        seen.extend(more);
    }
}

#[test]
fn a_signal_restores_the_terminal_and_ends_the_dashboard_with_that_signal() {
    for (tag, signal) in [("term", Signal::TERM), ("hup", Signal::HUP)] {
        // Arrange
        let mut dashboard = Dashboard::open(tag);
        let output = dashboard.output();
        read_until(&output, ENTER_SCREEN);

        // Act
        dashboard.signal(signal);

        // Assert
        read_until(&output, LEAVE_SCREEN);
        let status = dashboard.ended();
        assert_eq!(status.signal(), Some(signal.as_raw()), "{tag}: {status:?}");
    }
}
