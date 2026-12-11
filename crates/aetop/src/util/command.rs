// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Running another program with a deadline, behind a trait so a test never
//! starts a real one.

use std::fmt;
use std::io::{ErrorKind, Read};
use std::path::PathBuf;
use std::process::{ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// A program to run: what it is called with and how long it may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The working directory, or the caller's when `None`.
    pub cwd: Option<PathBuf>,
    pub timeout: Duration,
}

/// What a finished program printed. Its text is kept out of `Debug`, since a
/// caller may run a program whose output is a secret.
#[derive(Clone, PartialEq, Eq)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Output")
            .field("success", &self.success)
            .field("stdout_bytes", &self.stdout.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// No such program.
    NotFound,
    /// The program ran past its timeout and was killed. `reaped` is its exit
    /// status once the kill took effect.
    TimedOut { reaped: Option<ExitStatus> },
    /// The program could not be started or read.
    Io(String),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::NotFound => write!(f, "the program was not found"),
            RunError::TimedOut { .. } => write!(f, "the program did not finish in time"),
            RunError::Io(why) => write!(f, "the program could not run: {why}"),
        }
    }
}

pub trait CommandRunner: Send + Sync {
    fn run(&self, spec: &CommandSpec) -> Result<Output, RunError>;
}

/// How often the runner checks whether the child has finished.
const POLL: Duration = Duration::from_millis(20);
/// How long the runner waits for the output after the child has exited, since
/// a grandchild can keep the pipe open.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// Starts a real child process.
pub struct ProcessRunner;

impl CommandRunner for ProcessRunner {
    fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            ErrorKind::NotFound => RunError::NotFound,
            _ => RunError::Io(e.to_string()),
        })?;
        let output = drain(child.stdout.take());
        let deadline = Instant::now() + spec.timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let stdout = output.recv_timeout(DRAIN_GRACE).unwrap_or_default();
                    return Ok(Output {
                        success: status.success(),
                        stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    });
                }
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let reaped = child.wait().ok();
                    return Err(RunError::TimedOut { reaped });
                }
                Ok(None) => std::thread::sleep(POLL),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunError::Io(e.to_string()));
                }
            }
        }
    }
}

/// Reads the child's output on its own thread, so a full pipe never stalls the
/// child while the runner waits on it.
fn drain(stdout: Option<ChildStdout>) -> Receiver<Vec<u8>> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut bytes);
        }
        let _ = send.send(bytes);
    });
    receive
}

/// A runner a test scripts: it records every command and answers each with
/// the same result, so no process starts.
#[cfg(test)]
pub(crate) struct FakeRunner {
    answer: Result<Output, RunError>,
    calls: std::sync::Mutex<Vec<CommandSpec>>,
}

#[cfg(test)]
impl FakeRunner {
    pub(crate) fn answering(answer: Result<Output, RunError>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            answer,
            calls: std::sync::Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn printing(stdout: &str) -> std::sync::Arc<Self> {
        Self::answering(Ok(Output {
            success: true,
            stdout: stdout.to_string(),
        }))
    }

    pub(crate) fn calls(&self) -> Vec<CommandSpec> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
impl CommandRunner for FakeRunner {
    fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(spec.clone());
        self.answer.clone()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn a_child_past_its_timeout_is_killed_and_reaped_with_a_signal() {
        // Arrange
        let spec = CommandSpec {
            program: PathBuf::from("sleep"),
            args: vec!["60".to_string()],
            env: Vec::new(),
            cwd: None,
            timeout: Duration::from_millis(200),
        };

        // Act
        let result = ProcessRunner.run(&spec);

        // Assert
        let Err(RunError::TimedOut {
            reaped: Some(status),
        }) = result
        else {
            panic!("expected a timeout with a reaped child, got {result:?}");
        };
        assert!(status.signal().is_some());
    }
}
