// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The heartbeat a client posts to the collector to say it is still in use,
//! and the loop the open dashboard runs to post one every minute.

use crate::collector::{read_state, state_path, State};
use crate::receiver::HEARTBEAT_PATH;
use crate::run::Paths;
use crate::util::time::{Clock, SharedClock};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often an open dashboard posts a heartbeat.
pub const DASHBOARD_HEARTBEAT_SECS: u64 = 60;
/// The harness name a dashboard heartbeat carries.
pub const DASHBOARD_HARNESS: &str = "dashboard";
/// How long a client waits for the collector to answer a heartbeat. The
/// collector is on this host, so a longer wait means it is stuck.
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(500);
/// How often the dashboard loop reads the clock.
const PULSE_POLL: Duration = Duration::from_secs(1);
/// The shortest wait set on a socket, because a zero timeout is an error.
const MIN_WAIT: Duration = Duration::from_millis(1);
const HTTP_OK: &str = "200";

/// The body of `POST /v1/heartbeat`. Only the harness is required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
}

impl Heartbeat {
    /// Reads a request body. A body with no harness, or an empty one, is not a heartbeat.
    pub fn parse(body: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(body)
            .ok()
            .filter(|beat| !beat.harness.is_empty())
    }
}

/// What the open dashboard sends.
pub fn dashboard_beat() -> Heartbeat {
    Heartbeat {
        harness: DASHBOARD_HARNESS.to_string(),
        session_id: None,
        event: None,
    }
}

/// Posts `beat` to the collector `state` names and waits for its answer, but
/// not past `timeout` in all.
pub fn post(state: &State, beat: &Heartbeat, timeout: Duration) -> Result<(), String> {
    let body =
        serde_json::to_string(beat).map_err(|e| format!("cannot encode the heartbeat: {e}"))?;
    let deadline = Instant::now() + timeout;
    let left = || {
        deadline
            .saturating_duration_since(Instant::now())
            .max(MIN_WAIT)
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, state.port));
    let mut stream = TcpStream::connect_timeout(&addr, left())
        .map_err(|e| format!("cannot reach the collector on port {}: {e}", state.port))?;
    let request = format!(
        "POST {HEARTBEAT_PATH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        state.token,
        body.len()
    );
    stream
        .set_write_timeout(Some(left()))
        .and_then(|()| stream.write_all(request.as_bytes()))
        .map_err(|e| format!("cannot send the heartbeat: {e}"))?;
    stream
        .set_read_timeout(Some(left()))
        .map_err(|e| format!("cannot wait for the collector: {e}"))?;
    let mut status_line = String::new();
    BufReader::new(stream)
        .read_line(&mut status_line)
        .map_err(|e| format!("the collector did not answer the heartbeat: {e}"))?;
    match status_line.split(' ').nth(1) {
        Some(HTTP_OK) => Ok(()),
        other => Err(format!(
            "the collector answered the heartbeat with status {}",
            other.unwrap_or("none")
        )),
    }
}

/// Runs a step every `every` of a clock's time until it is dropped. A clock
/// a test moves by hand cannot wake a sleeping thread, so the loop reads it
/// every `poll`.
pub struct Pulse {
    close: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Pulse {
    pub fn start(
        clock: SharedClock,
        every: Duration,
        poll: Duration,
        step: impl FnMut() + Send + 'static,
    ) -> Self {
        Self::start_after(clock, every, every, poll, step)
    }

    /// Like [`Self::start`], with the first step after `first`, which may be
    /// zero.
    pub fn start_after(
        clock: SharedClock,
        first: Duration,
        every: Duration,
        poll: Duration,
        mut step: impl FnMut() + Send + 'static,
    ) -> Self {
        let (close, closed) = std::sync::mpsc::channel::<()>();
        let every = i64::try_from(every.as_secs()).unwrap_or(i64::MAX);
        let first = i64::try_from(first.as_secs()).unwrap_or(i64::MAX);
        let mut next = clock.now_secs().saturating_add(first);
        let thread = std::thread::spawn(move || {
            // Any message, or the sender dropping, ends the loop.
            while matches!(closed.recv_timeout(poll), Err(RecvTimeoutError::Timeout)) {
                let now = clock.now_secs();
                if now >= next {
                    step();
                    next = now.saturating_add(every);
                }
            }
        });
        Self {
            close: Some(close),
            thread: Some(thread),
        }
    }
}

impl Drop for Pulse {
    fn drop(&mut self) {
        self.close.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Posts a dashboard heartbeat every minute to whichever collector
/// `collector.json` names, until the returned value is dropped. A collector
/// that is down or does not answer is skipped: the dashboard works without it.
pub fn start_dashboard_pulse(paths: &Paths) -> Pulse {
    let path = state_path(paths);
    Pulse::start(
        crate::util::time::SharedClock::Wall,
        Duration::from_secs(DASHBOARD_HEARTBEAT_SECS),
        PULSE_POLL,
        move || {
            if let Some(state) = read_state(&path).filter(|s| s.pid != 0 && s.port != 0) {
                let _ = post(&state, &dashboard_beat(), HEARTBEAT_TIMEOUT);
            }
        },
    )
}

#[cfg(test)]
pub(crate) mod test_endpoint {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::{Arc, Mutex, PoisonError};

    /// A loopback server that answers every request 200 and keeps what it saw.
    pub(crate) struct Recorder {
        pub(crate) port: u16,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Recorder {
        pub(crate) fn start() -> Self {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let kept = Arc::clone(&seen);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { return };
                    let request = read_request(&mut stream);
                    kept.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(request);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                }
            });
            Self { port, seen }
        }

        /// The head and body of every request so far, one string each.
        pub(crate) fn requests(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    fn read_request(stream: &mut impl Read) -> String {
        let mut bytes = Vec::new();
        let mut byte = [0u8; 1];
        while !bytes.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
            bytes.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&bytes).into_owned();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .and_then(|n| n.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; length];
        let _ = stream.read_exact(&mut body);
        head + &String::from_utf8_lossy(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::test_endpoint::Recorder;
    use super::*;
    use crate::collector::State;
    use crate::util::time::FakeClock;
    use crate::util::within;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    const TOKEN: &str = "tok";
    const PROMPT: Duration = Duration::from_secs(2);
    const TEST_POLL: Duration = Duration::from_millis(5);
    /// Long enough for the loop to read the clock many times.
    const SETTLE: Duration = Duration::from_millis(250);

    fn state(port: u16) -> State {
        State {
            port,
            token: TOKEN.into(),
            ..State::default()
        }
    }

    #[test]
    fn a_heartbeat_is_posted_with_the_bearer_token_and_a_json_body() {
        // Arrange
        let endpoint = Recorder::start();
        let beat = Heartbeat {
            harness: "claude-code".into(),
            session_id: Some("s1".into()),
            event: Some("turn".into()),
        };

        // Act
        let sent = post(&state(endpoint.port), &beat, PROMPT);

        // Assert
        assert_eq!(sent, Ok(()));
        let seen = endpoint.requests();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0].starts_with("POST /v1/heartbeat HTTP/1.1\r\n"),
            "{}",
            seen[0]
        );
        assert!(
            seen[0].contains("Authorization: Bearer tok\r\n"),
            "{}",
            seen[0]
        );
        assert!(
            seen[0].contains("Content-Type: application/json\r\n"),
            "{}",
            seen[0]
        );
        assert!(
            seen[0].ends_with(r#"{"harness":"claude-code","session_id":"s1","event":"turn"}"#),
            "{}",
            seen[0]
        );
    }

    #[test]
    fn a_heartbeat_to_a_port_nobody_listens_on_is_an_error_not_a_wait() {
        // Arrange
        let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = unused.local_addr().unwrap().port();
        drop(unused);

        // Act
        let sent = post(&state(port), &dashboard_beat(), PROMPT);

        // Assert
        assert!(sent.is_err());
    }

    #[test]
    fn three_minutes_open_give_three_heartbeats_and_none_after_it_closes() {
        // Arrange
        let clock = FakeClock::at(1_000_000);
        let sent = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&sent);
        let pulse = Pulse::start(
            clock.clone().into(),
            Duration::from_secs(DASHBOARD_HEARTBEAT_SECS),
            TEST_POLL,
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
            },
        );

        // Act
        for minute in 1..=3 {
            clock.advance(i64::try_from(DASHBOARD_HEARTBEAT_SECS).unwrap());
            // Assert
            assert!(
                within(PROMPT, || sent.load(Ordering::SeqCst) == minute),
                "minute {minute}"
            );
        }
        drop(pulse);
        clock.advance(i64::try_from(DASHBOARD_HEARTBEAT_SECS).unwrap());
        std::thread::sleep(SETTLE);

        // Assert
        assert_eq!(sent.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_dashboard_beat_names_the_dashboard() {
        assert_eq!(dashboard_beat().harness, DASHBOARD_HARNESS);
        assert_eq!(dashboard_beat().session_id, None);
    }
}
