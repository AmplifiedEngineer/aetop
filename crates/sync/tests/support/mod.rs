// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! A scripted fake HTTP server on 127.0.0.1 that records what it receives.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use aetop_sync::settings::{Settings, SettingsStore};

/// An agent for the loopback fake server: no proxy, so a developer's proxy
/// variables cannot send the test traffic elsewhere.
pub(crate) fn loopback_agent() -> ureq::Agent {
    ureq::Agent::config_builder().proxy(None).build().into()
}

/// Settings kept in memory, counting saves. An unreadable one fails both ways,
/// like a settings file that cannot be parsed.
pub(crate) struct MemorySettings {
    current: RefCell<Settings>,
    saves: Cell<usize>,
    unreadable: Option<String>,
}

impl MemorySettings {
    pub(crate) fn new() -> Self {
        Self {
            current: RefCell::new(Settings::default()),
            saves: Cell::new(0),
            unreadable: None,
        }
    }

    pub(crate) fn unreadable(reason: &str) -> Self {
        Self {
            unreadable: Some(reason.to_string()),
            ..Self::new()
        }
    }

    pub(crate) fn set(&self, settings: Settings) {
        *self.current.borrow_mut() = settings;
    }

    pub(crate) fn get(&self) -> Settings {
        self.current.borrow().clone()
    }

    pub(crate) fn saves(&self) -> usize {
        self.saves.get()
    }
}

impl SettingsStore for MemorySettings {
    fn load(&self) -> Result<Settings, String> {
        match &self.unreadable {
            Some(reason) => Err(reason.clone()),
            None => Ok(self.get()),
        }
    }

    fn save(&self, settings: &Settings) -> Result<(), String> {
        if let Some(reason) = &self.unreadable {
            return Err(reason.clone());
        }
        self.saves.set(self.saves.get() + 1);
        self.set(settings.clone());
        Ok(())
    }

    fn clear_reset_watermark(&self, pushed: &Settings) -> Result<(), String> {
        if let Some(reason) = &self.unreadable {
            return Err(reason.clone());
        }
        let mut current = self.current.borrow_mut();
        if current.accounts == pushed.accounts {
            current.reset_watermark = false;
        }
        Ok(())
    }
}

/// Placeholder in a reply body, replaced by the received Authorization header.
pub(crate) const ECHO_AUTH: &str = "{auth}";

#[derive(Clone)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: String,
}

impl Reply {
    pub(crate) fn new(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.to_string(),
        }
    }
}

pub(crate) struct Received {
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
}

impl Received {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

pub(crate) struct FakeServer {
    pub(crate) url: String,
    requests: Arc<Mutex<Vec<Received>>>,
}

impl FakeServer {
    /// Replies follow the script in order; the last one repeats.
    pub(crate) fn start(script: Vec<Reply>) -> Self {
        Self::start_with(move |turn, _| script[turn.min(script.len() - 1)].clone())
    }

    /// `respond` gets the zero-based request number and the request.
    pub(crate) fn start_with(respond: impl Fn(usize, &Received) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        thread::spawn(move || {
            for (turn, stream) in listener.incoming().flatten().enumerate() {
                serve(stream, &|received| respond(turn, received), &seen);
            }
        });
        Self { url, requests }
    }

    pub(crate) fn requests(&self) -> std::sync::MutexGuard<'_, Vec<Received>> {
        self.requests.lock().unwrap()
    }
}

fn serve(stream: TcpStream, respond: &dyn Fn(&Received) -> Reply, seen: &Mutex<Vec<Received>>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut headers = Vec::new();
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    let length = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let received = Received {
        headers,
        body: String::from_utf8(body).unwrap(),
    };
    let auth = received.header("authorization").unwrap_or("").to_string();
    let reply = respond(&received);
    seen.lock().unwrap().push(received);
    let body = reply.body.replace(ECHO_AUTH, &auth);
    let text = format!(
        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.status,
        body.len(),
        body
    );
    reader.get_mut().write_all(text.as_bytes()).unwrap();
}
