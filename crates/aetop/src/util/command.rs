// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Running another program with a deadline, behind a trait so a test never
//! starts a real one.

use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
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
    /// What the program reads on its standard input.
    pub input: Option<String>,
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

impl<T: CommandRunner> CommandRunner for std::sync::Arc<T> {
    fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
        self.as_ref().run(spec)
    }
}

/// How often the runner checks whether the child has finished.
const POLL: Duration = Duration::from_millis(20);
/// How long the runner waits for the output after the child has exited, since
/// a grandchild can keep the pipe open.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// Starts a real child process.
#[derive(Clone, Copy)]
pub struct ProcessRunner;

impl CommandRunner for ProcessRunner {
    fn run(&self, spec: &CommandSpec) -> Result<Output, RunError> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(if spec.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        // A group of its own lets a timeout kill the child's descendants too.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|e| match e.kind() {
            ErrorKind::NotFound => RunError::NotFound,
            _ => RunError::Io(e.to_string()),
        })?;
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), spec.input.clone()) {
            // On a thread, since a full pipe waits on a child that reads slowly.
            std::thread::spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            });
        }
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
                    kill_group(&child);
                    let _ = child.kill();
                    let reaped = child.wait().ok();
                    return Err(RunError::TimedOut { reaped });
                }
                Ok(None) => std::thread::sleep(POLL),
                Err(e) => {
                    kill_group(&child);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RunError::Io(e.to_string()));
                }
            }
        }
    }
}

/// Kills the child's whole process group, so a grandchild cannot outlive it.
#[cfg(unix)]
fn kill_group(child: &Child) {
    // `Pid` rejects 0 and negative ids, which `kill` would take as groups.
    if let Some(pid) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
}

#[cfg(not(unix))]
fn kill_group(_child: &Child) {}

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
    fn a_child_reads_the_input_even_when_it_is_larger_than_a_pipe() {
        let input = "x".repeat(300_000);
        let spec = CommandSpec {
            program: PathBuf::from("wc"),
            args: vec!["-c".to_string()],
            env: Vec::new(),
            cwd: None,
            timeout: GRANDCHILD_TEST_TIMEOUT,
            input: Some(input),
        };

        let output = ProcessRunner.run(&spec).unwrap();

        assert!(output.success);
        assert_eq!(output.stdout.trim(), "300000");
    }

    #[test]
    fn a_child_past_its_timeout_is_killed_and_reaped_with_a_signal() {
        // Arrange
        let spec = CommandSpec {
            program: PathBuf::from("sleep"),
            args: vec!["60".to_string()],
            env: Vec::new(),
            cwd: None,
            timeout: Duration::from_millis(200),
            input: None,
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

    const GRANDCHILD_GONE_WITHIN: Duration = Duration::from_secs(2);

    /// Whether the process still runs. A zombie counts as gone, since a
    /// container without a reaping init leaves one behind.
    fn is_running(pid: rustix::process::Pid) -> bool {
        if rustix::process::test_kill_process(pid).is_err() {
            return false;
        }
        let stat = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.as_raw_nonzero().get().to_string()])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    /// Generous so a loaded runner writes the pid file before the timeout.
    const GRANDCHILD_TEST_TIMEOUT: Duration = Duration::from_millis(1500);

    /// Removes the pid file and kills any surviving grandchild, even when an
    /// assertion panics.
    struct GrandchildCleanup(PathBuf);

    impl Drop for GrandchildCleanup {
        fn drop(&mut self) {
            if let Some(pid) = std::fs::read_to_string(&self.0)
                .ok()
                .and_then(|raw| raw.trim().parse::<i32>().ok())
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_grandchild_is_killed_with_a_child_that_times_out() {
        // Arrange
        let pid_file =
            std::env::temp_dir().join(format!("aetop-grandchild-{}", std::process::id()));
        let _cleanup = GrandchildCleanup(pid_file.clone());
        let spec = CommandSpec {
            program: PathBuf::from("sh"),
            args: vec![
                "-c".to_string(),
                format!("sleep 30 & echo $! > '{}'; wait", pid_file.display()),
            ],
            env: Vec::new(),
            cwd: None,
            timeout: GRANDCHILD_TEST_TIMEOUT,
            input: None,
        };

        // Act
        let result = ProcessRunner.run(&spec);

        // Assert
        assert!(
            matches!(result, Err(RunError::TimedOut { .. })),
            "got {result:?}"
        );
        let raw: i32 = std::fs::read_to_string(&pid_file)
            .expect("the shell should have written the grandchild pid")
            .trim()
            .parse()
            .expect("the grandchild pid should be a number");
        let pid = rustix::process::Pid::from_raw(raw).expect("a valid pid");
        let deadline = Instant::now() + GRANDCHILD_GONE_WITHIN;
        while is_running(pid) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        assert!(
            !is_running(pid),
            "grandchild {raw} was still running after the timeout"
        );
    }
}
