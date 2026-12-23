// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Claude Code's plan windows from Anthropic's usage endpoint, called with the
//! login token Claude Code keeps in the macOS Keychain.
//!
//! This is the only file that names the Anthropic API host. The token is read
//! before every call, sent only in the `Authorization` header of that one
//! request, and dropped after it. It is never stored, logged, cached or put
//! in an error value.

use crate::harness::claude_code::ID;
use crate::http::{build_agent, proxy_from_process_env, scheme_allows, ProxySetting};
use crate::http::{Redirects, SchemePolicy};
use crate::limits::source::LimitsSource;
use crate::limits::store::{LimitRow, Source, Window};
use crate::util::command::{CommandRunner, CommandSpec};
use crate::util::time::Clock;
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;
use ureq::http::Uri;
use ureq::Agent;

/// The production host, the only one that ever receives the token.
pub const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
/// How long one call to the usage endpoint may take.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

const USAGE_PATH: &str = "/api/oauth/usage";
const BETA_HEADER: &str = "anthropic-beta";
const BETA_VALUE: &str = "oauth-2025-04-20";
const AUTHORIZATION_HEADER: &str = "Authorization";
const BEARER_PREFIX: &str = "Bearer ";
const OK_STATUS: u16 = 200;
/// A usage reply is a few kilobytes; this stops a hostile body from filling memory.
const MAX_REPLY_BYTES: u64 = 1_048_576;

const SECURITY_PROGRAM: &str = "/usr/bin/security";
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";
const KEYCHAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Claude Code stores `expiresAt` as milliseconds since the epoch.
const MILLIS_PER_SECOND: i64 = 1_000;

/// Which operating system the source runs on. Only macOS keeps the token in
/// the Keychain, so the other platforms use the probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        }
    }
}

/// What stopped a read, by step. It carries no text from the reply or the
/// Keychain, so nothing secret can reach a log through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    BaseUrlRefused,
    ProxyInvalid,
    NoUser,
    KeychainUnreadable,
    CredentialsMalformed,
    Expired,
    HostMismatch,
    Timeout,
    Transport,
    Status(u16),
    ReplyMalformed,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenError::BaseUrlRefused => {
                write!(f, "the scheme policy does not allow the base URL")
            }
            TokenError::ProxyInvalid => write!(f, "the proxy setting is not valid"),
            TokenError::NoUser => write!(f, "the macOS user name is unknown"),
            TokenError::KeychainUnreadable => write!(f, "the Keychain item could not be read"),
            TokenError::CredentialsMalformed => write!(f, "the Keychain item has no usable login"),
            TokenError::Expired => write!(f, "the login token has expired"),
            TokenError::HostMismatch => write!(f, "the request host is not the base URL host"),
            TokenError::Timeout => write!(f, "the usage request timed out"),
            TokenError::Transport => write!(f, "the usage request could not be sent"),
            TokenError::Status(code) => write!(f, "the usage endpoint answered {code}"),
            TokenError::ReplyMalformed => write!(f, "the usage reply could not be read"),
        }
    }
}

/// The login token. It has no `Debug`, `Display`, `Clone` or `Serialize`, so
/// no derive or format call can copy it into text.
struct Token(String);

#[derive(Deserialize)]
struct Credentials {
    #[serde(rename = "claudeAiOauth")]
    oauth: OAuth,
}

#[derive(Deserialize)]
struct OAuth {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(rename = "expiresAt")]
    expires_at_millis: i64,
}

/// The usage endpoint's client: its own agent, with redirects off.
pub struct UsageClient {
    agent: Agent,
    base_url: String,
    base_host: String,
}

impl UsageClient {
    /// A client for `base_url` under `policy`, through the proxy of the process
    /// environment. Fails when the policy does not allow `base_url`, so
    /// production given a plain http URL never sends a request.
    pub fn new(
        policy: SchemePolicy,
        base_url: &str,
        timeout: Duration,
    ) -> Result<Self, TokenError> {
        Self::with_proxy(policy, base_url, timeout, proxy_from_process_env())
    }

    pub fn with_proxy(
        policy: SchemePolicy,
        base_url: &str,
        timeout: Duration,
        proxy: Option<ProxySetting>,
    ) -> Result<Self, TokenError> {
        if !scheme_allows(policy, base_url) {
            return Err(TokenError::BaseUrlRefused);
        }
        let base_host = host_of(base_url).ok_or(TokenError::BaseUrlRefused)?;
        Ok(Self {
            agent: build_agent(policy, proxy, Redirects::Off, timeout)
                .map_err(|_| TokenError::ProxyInvalid)?,
            base_url: base_url.trim_end_matches('/').to_string(),
            base_host,
        })
    }

    /// The `Authorization` value for a request to `url`, or `None` when its
    /// host is not the base URL host. Redirects being off is the guard that
    /// keeps the token from a second host; this check is a second line only,
    /// so never turn redirects on relying on it.
    fn authorization_for(&self, url: &str, token: &Token) -> Option<String> {
        (host_of(url)? == self.base_host).then(|| format!("{BEARER_PREFIX}{}", token.0))
    }

    fn fetch(&self, token: &Token) -> Result<String, TokenError> {
        let url = format!("{}{USAGE_PATH}", self.base_url);
        let authorization = self
            .authorization_for(&url, token)
            .ok_or(TokenError::HostMismatch)?;
        let mut response = self
            .agent
            .get(&url)
            .header(AUTHORIZATION_HEADER, authorization)
            .header(BETA_HEADER, BETA_VALUE)
            .call()
            .map_err(classify)?;
        if response.status().as_u16() != OK_STATUS {
            return Err(TokenError::Status(response.status().as_u16()));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_REPLY_BYTES)
            .read_to_string()
            .map_err(|_| TokenError::Transport)
    }
}

fn host_of(url: &str) -> Option<String> {
    let uri: Uri = url.parse().ok()?;
    uri.host().map(str::to_string)
}

fn classify(error: ureq::Error) -> TokenError {
    match error {
        ureq::Error::StatusCode(code) => TokenError::Status(code),
        ureq::Error::Timeout(_) => TokenError::Timeout,
        _ => TokenError::Transport,
    }
}

pub struct TokenSource<R> {
    runner: R,
    home: PathBuf,
    platform: Platform,
    user: Option<String>,
    client: UsageClient,
}

impl<R: CommandRunner> TokenSource<R> {
    pub fn new(
        runner: R,
        home: PathBuf,
        platform: Platform,
        user: Option<String>,
        client: UsageClient,
    ) -> Self {
        Self {
            runner,
            home,
            platform,
            user,
            client,
        }
    }

    fn try_read(&self, clock: &dyn Clock) -> Result<Vec<LimitRow>, TokenError> {
        if self.platform != Platform::MacOs || !crate::config::token_fetch_enabled(&self.home) {
            return Ok(Vec::new());
        }
        let now = clock.now_secs();
        let token = self.read_token(now)?;
        let body = self.client.fetch(&token)?;
        drop(token);
        parse_usage(&body, now)
    }

    fn read_token(&self, now: i64) -> Result<Token, TokenError> {
        let user = self.user.as_deref().ok_or(TokenError::NoUser)?;
        let spec = CommandSpec {
            program: PathBuf::from(SECURITY_PROGRAM),
            args: [
                "find-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                user,
                "-w",
            ]
            .map(String::from)
            .to_vec(),
            env: Vec::new(),
            cwd: None,
            timeout: KEYCHAIN_TIMEOUT,
        };
        let output = self
            .runner
            .run(&spec)
            .ok()
            .filter(|output| output.success)
            .ok_or(TokenError::KeychainUnreadable)?;
        let credentials: Credentials =
            serde_json::from_str(&output.stdout).map_err(|_| TokenError::CredentialsMalformed)?;
        if credentials.oauth.expires_at_millis <= now.saturating_mul(MILLIS_PER_SECOND) {
            return Err(TokenError::Expired);
        }
        Ok(Token(credentials.oauth.access_token))
    }
}

impl<R: CommandRunner> LimitsSource for TokenSource<R> {
    fn read(&self, clock: &dyn Clock) -> Vec<LimitRow> {
        self.try_read(clock).unwrap_or_else(|error| {
            // The error names the step that stopped and carries no secret.
            crate::say::notice_once(&format!("login token limits: {error}"));
            Vec::new()
        })
    }
}

/// The reply's windows with the key each one has at the top of the reply and
/// as the `kind` of a `limits` entry.
const WINDOW_KEYS: [(&str, Window); 2] = [
    ("five_hour", Window::FiveHour),
    ("seven_day", Window::SevenDay),
];

/// The five hour and seven day rows of a usage reply. A window missing at the
/// top of the reply is taken from the `limits` list.
fn parse_usage(body: &str, now: i64) -> Result<Vec<LimitRow>, TokenError> {
    let root: Value = serde_json::from_str(body).map_err(|_| TokenError::ReplyMalformed)?;
    let listed = root.get("limits").and_then(Value::as_array);
    Ok(WINDOW_KEYS
        .iter()
        .filter_map(|(key, window)| {
            let (used_percent, resets_at) = root
                .get(key)
                .and_then(|node| reading(node, "utilization_precise", "utilization"))
                .or_else(|| {
                    let entry = listed?
                        .iter()
                        .find(|e| e.get("kind").and_then(Value::as_str) == Some(key))?;
                    reading(entry, "percent_precise", "percent")
                })?;
            Some(LimitRow {
                harness: ID.to_string(),
                window: *window,
                source: Source::Token,
                used_percent,
                resets_at,
                read_at: now,
            })
        })
        .collect())
}

/// The percent and reset time of one window node, the precise percent when it
/// has one. A percent that is negative or not a number gives nothing.
fn reading(node: &Value, precise_key: &str, rounded_key: &str) -> Option<(f64, i64)> {
    let percent = [precise_key, rounded_key]
        .iter()
        .find_map(|key| node.get(key)?.as_f64())
        .filter(|percent| percent.is_finite() && *percent >= 0.0)?;
    let resets_at = node.get("resets_at")?.as_str()?.parse::<Timestamp>().ok()?;
    Some((percent, resets_at.as_second()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::command::{FakeRunner, Output, RunError};
    use crate::util::time::FakeClock;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::Mutex;

    const NOW: i64 = 1_797_001_200;
    const SENTINEL: &str = "sentinel-token-7f3a9c1e";
    const USER: &str = "tester";
    const HOUR_MILLIS: i64 = 3_600_000;
    /// Short, so the timeout scenarios are quick, and not the production value.
    const TEST_TIMEOUT: Duration = Duration::from_millis(400);

    /// A loopback listener that records every request head and answers each
    /// with whatever `reply` builds from it.
    struct Listener {
        base_url: String,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Listener {
        fn start(reply: impl Fn(&str) -> String + Send + Sync + 'static) -> Listener {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            let seen: Arc<Mutex<Vec<String>>> = Arc::default();
            let record = Arc::clone(&seen);
            let reply = Arc::new(reply);
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let record = Arc::clone(&record);
                    let reply = Arc::clone(&reply);
                    std::thread::spawn(move || {
                        let mut stream = stream;
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        while !head.ends_with(b"\r\n\r\n")
                            && stream.read(&mut byte).unwrap_or(0) == 1
                        {
                            head.push(byte[0]);
                        }
                        let head = String::from_utf8_lossy(&head).into_owned();
                        record.lock().unwrap().push(head.clone());
                        let _ = stream.write_all(reply(&head).as_bytes());
                    });
                }
            });
            Listener { base_url, seen }
        }

        fn requests(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    fn redirect_to(location: &str) -> String {
        format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn keychain_item(expires_at_millis: i64) -> String {
        format!(
            r#"{{"claudeAiOauth":{{"accessToken":"{SENTINEL}","expiresAt":{expires_at_millis}}}}}"#
        )
    }

    fn live_item() -> String {
        keychain_item(NOW * MILLIS_PER_SECOND + HOUR_MILLIS)
    }

    fn source_with(
        runner: &Arc<FakeRunner>,
        base_url: &str,
        token_fetch: Option<bool>,
        platform: Platform,
    ) -> TokenSource<Arc<FakeRunner>> {
        let client =
            UsageClient::with_proxy(SchemePolicy::LoopbackHttp, base_url, TEST_TIMEOUT, None)
                .unwrap();
        let home = crate::util::scratch_dir("token-home");
        if let Some(answer) = token_fetch {
            crate::config::write_key(&home, crate::config::TOKEN_FETCH_KEY, &json!(answer))
                .unwrap();
        }
        TokenSource::new(
            runner.clone(),
            home,
            platform,
            Some(USER.to_string()),
            client,
        )
    }

    /// A source that is on and runs on macOS.
    fn source(runner: &Arc<FakeRunner>, base_url: &str) -> TokenSource<Arc<FakeRunner>> {
        source_with(runner, base_url, Some(true), Platform::MacOs)
    }

    #[test]
    fn a_redirect_is_not_followed_even_to_a_host_the_checks_allow() {
        // Arrange
        let target = Listener::start(|_| String::new());
        let location = format!("{}{USAGE_PATH}", target.base_url);
        let server = Listener::start(move |_| redirect_to(&location));
        let runner = FakeRunner::printing(&live_item());
        let source = source(&runner, &server.base_url);

        // Act
        let rows = source.read(FakeClock::at(NOW).as_ref());

        // Assert
        assert!(rows.is_empty());
        assert_eq!(server.requests().len(), 1);
        assert!(target.requests().is_empty());
    }

    #[test]
    fn a_request_to_another_host_gets_no_authorization_header() {
        // Arrange
        let client = UsageClient::with_proxy(
            SchemePolicy::LoopbackHttp,
            "http://127.0.0.1:4000",
            TEST_TIMEOUT,
            None,
        )
        .unwrap();
        let token = Token(SENTINEL.to_string());

        // Act
        let other_host = client.authorization_for("https://other.example/api/oauth/usage", &token);
        let same_host = client.authorization_for("http://127.0.0.1:4001/api/oauth/usage", &token);

        // Assert
        assert_eq!(other_host, None);
        assert_eq!(same_host, Some(format!("Bearer {SENTINEL}")));
    }

    #[test]
    fn an_expired_token_falls_through_without_a_request() {
        // Arrange
        let server = Listener::start(|_| String::new());
        let now_millis = NOW * MILLIS_PER_SECOND;
        for (name, expires_at) in [("at now", now_millis), ("before now", now_millis - 1)] {
            let runner = FakeRunner::printing(&keychain_item(expires_at));
            let source = source(&runner, &server.base_url);

            // Act
            let result = source.try_read(FakeClock::at(NOW).as_ref());

            // Assert
            assert_eq!(result, Err(TokenError::Expired), "{name}");
        }
        assert!(server.requests().is_empty());
    }

    #[test]
    fn a_source_that_is_off_makes_no_keychain_read() {
        // Arrange
        let server = Listener::start(|_| String::new());
        let cases = [
            ("unset", None, Platform::MacOs),
            ("false", Some(false), Platform::MacOs),
            ("another platform", Some(true), Platform::Other),
        ];
        for (name, token_fetch, platform) in cases {
            let runner = FakeRunner::printing(&live_item());
            let source = source_with(&runner, &server.base_url, token_fetch, platform);

            // Act
            let rows = source.read(FakeClock::at(NOW).as_ref());

            // Assert
            assert!(rows.is_empty(), "{name}");
            assert!(runner.calls().is_empty(), "{name}");
        }
        assert!(server.requests().is_empty());
    }

    #[test]
    fn the_production_constructor_refuses_a_plain_http_base_url() {
        // Arrange
        let server = Listener::start(|_| String::new());

        // Act
        let client = UsageClient::new(SchemePolicy::HttpsOnly, &server.base_url, TEST_TIMEOUT);

        // Assert
        assert!(matches!(client, Err(TokenError::BaseUrlRefused)));
        assert!(server.requests().is_empty());
    }

    const REPLY: &str =
        include_str!("../../../../tests/fixtures/limits/claude-code-oauth-usage.json");
    const FIVE_HOUR_RESET: i64 = NOW + 12_600;
    const SEVEN_DAY_RESET: i64 = NOW + 252_000;

    fn token_row(window: Window, used_percent: f64, resets_at: i64) -> LimitRow {
        LimitRow {
            harness: ID.to_string(),
            window,
            source: Source::Token,
            used_percent,
            resets_at,
            read_at: NOW,
        }
    }

    fn ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn a_recorded_reply_becomes_the_two_windows() {
        // Arrange
        let expected = vec![
            token_row(Window::FiveHour, 23.4, FIVE_HOUR_RESET),
            token_row(Window::SevenDay, 41.5, SEVEN_DAY_RESET),
        ];

        // Act
        let rows = parse_usage(REPLY, NOW);

        // Assert
        assert_eq!(rows, Ok(expected));
    }

    #[test]
    fn a_window_missing_at_the_top_is_taken_from_the_limits_list() {
        // Arrange
        let reply = r#"{"limits":[
            {"kind":"seven_day","percent":41,"percent_precise":41.5,"resets_at":"2026-12-14T13:00:00+00:00"},
            {"kind":"five_hour","percent":23,"resets_at":"2026-12-11T18:30:00+00:00"}]}"#;

        // Act
        let rows = parse_usage(reply, NOW);

        // Assert
        assert_eq!(
            rows,
            Ok(vec![
                token_row(Window::FiveHour, 23.0, FIVE_HOUR_RESET),
                token_row(Window::SevenDay, 41.5, SEVEN_DAY_RESET),
            ])
        );
    }

    #[test]
    fn a_window_with_an_unusable_percent_or_time_is_skipped() {
        // Arrange
        let reply = r#"{
            "five_hour":{"utilization_precise":-1.0,"resets_at":"2026-12-11T18:30:00+00:00"},
            "seven_day":{"utilization":41,"resets_at":"soon"}}"#;

        // Act
        let rows = parse_usage(reply, NOW);

        // Assert
        assert_eq!(rows, Ok(Vec::new()));
    }

    #[test]
    fn a_live_token_and_a_good_reply_give_rows_with_the_token_only_in_the_header() {
        // Arrange
        let server = Listener::start(|_| ok(REPLY));
        let runner = FakeRunner::printing(&live_item());
        let source = source(&runner, &server.base_url);

        // Act
        let rows = source.read(FakeClock::at(NOW).as_ref());

        // Assert
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.source == Source::Token));
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let head = requests[0].to_lowercase();
        assert!(head.starts_with("get /api/oauth/usage "), "{head}");
        assert!(head.contains("anthropic-beta: oauth-2025-04-20"), "{head}");
        assert!(
            head.contains(&format!("authorization: bearer {SENTINEL}")),
            "{head}"
        );
    }

    #[test]
    fn each_call_reads_the_keychain_again() {
        // Arrange
        let server = Listener::start(|_| ok(REPLY));
        let runner = FakeRunner::printing(&live_item());
        let source = source(&runner, &server.base_url);
        let clock = FakeClock::at(NOW);

        // Act
        source.read(clock.as_ref());
        source.read(clock.as_ref());

        // Assert
        let calls = runner.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].program, PathBuf::from("/usr/bin/security"));
        assert_eq!(
            calls[0].args,
            [
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-a",
                USER,
                "-w"
            ]
        );
    }

    fn status(code: u16) -> String {
        format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    /// One way a call can go. `target` is a second listener the case's reply
    /// points to, which must never see a request.
    struct Case {
        name: &'static str,
        /// How the call ends, `None` for the good call.
        ends_with: Option<TokenError>,
        source: TokenSource<Arc<FakeRunner>>,
        server: Listener,
        target: Option<Listener>,
    }

    fn case(
        name: &'static str,
        ends_with: Option<TokenError>,
        keychain: Result<Output, RunError>,
        reply: Reply,
    ) -> Case {
        let (server, target) = match reply {
            Reply::Raw(raw) => (Listener::start(move |_| raw.clone()), None),
            Reply::Redirect => {
                let target = Listener::start(|_| String::new());
                let location = format!("{}{USAGE_PATH}", target.base_url);
                (
                    Listener::start(move |_| redirect_to(&location)),
                    Some(target),
                )
            }
            Reply::Stall => (
                Listener::start(|_| {
                    std::thread::sleep(TEST_TIMEOUT * 3);
                    ok(REPLY)
                }),
                None,
            ),
        };
        let source = source(&FakeRunner::answering(keychain), &server.base_url);
        Case {
            name,
            ends_with,
            source,
            server,
            target,
        }
    }

    enum Reply {
        Raw(String),
        Redirect,
        Stall,
    }

    fn printed(stdout: &str) -> Result<Output, RunError> {
        Ok(Output {
            success: true,
            stdout: stdout.to_string(),
        })
    }

    /// The good call first, then every way a call falls through.
    fn cases() -> Vec<Case> {
        let expired = keychain_item(NOW * MILLIS_PER_SECOND);
        let no_expiry = format!(r#"{{"claudeAiOauth":{{"accessToken":"{SENTINEL}"}}}}"#);
        let item_not_found = Ok(Output {
            success: false,
            stdout: "security: the specified item could not be found".to_string(),
        });
        let live = || printed(&live_item());
        let good = || Reply::Raw(ok(REPLY));
        vec![
            case("a good call", None, live(), good()),
            case(
                "redirect",
                Some(TokenError::Status(302)),
                live(),
                Reply::Redirect,
            ),
            case(
                "expired",
                Some(TokenError::Expired),
                printed(&expired),
                good(),
            ),
            case(
                "no keychain item",
                Some(TokenError::KeychainUnreadable),
                Err(RunError::NotFound),
                good(),
            ),
            case(
                "security exits non-zero",
                Some(TokenError::KeychainUnreadable),
                item_not_found,
                good(),
            ),
            case(
                "not json",
                Some(TokenError::CredentialsMalformed),
                printed(&format!("not json {SENTINEL}")),
                good(),
            ),
            case(
                "no expiry",
                Some(TokenError::CredentialsMalformed),
                printed(&no_expiry),
                good(),
            ),
            case(
                "401",
                Some(TokenError::Status(401)),
                live(),
                Reply::Raw(status(401)),
            ),
            case(
                "429",
                Some(TokenError::Status(429)),
                live(),
                Reply::Raw(status(429)),
            ),
            case("timeout", Some(TokenError::Timeout), live(), Reply::Stall),
            case(
                "malformed reply",
                Some(TokenError::ReplyMalformed),
                live(),
                Reply::Raw(ok("{not json")),
            ),
        ]
    }

    #[test]
    fn every_way_a_call_can_fail_falls_through_with_no_row() {
        for case in cases().iter().filter(|c| c.name != "a good call") {
            // Arrange
            let clock = FakeClock::at(NOW);

            // Act
            let result = case.source.try_read(clock.as_ref());
            let rows = case.source.read(clock.as_ref());

            // Assert
            assert_eq!(result, Err(case.ends_with.unwrap()), "{}", case.name);
            assert!(rows.is_empty(), "{}", case.name);
        }
    }

    #[test]
    fn the_token_is_only_ever_in_the_authorization_header_of_the_injected_host() {
        for case in cases() {
            // Arrange
            let clock = FakeClock::at(NOW);

            // Act
            case.source.try_read(clock.as_ref()).ok();

            // Assert
            assert!(
                case.target.iter().all(|t| t.requests().is_empty()),
                "{}",
                case.name
            );
            for request in case.server.requests() {
                for line in request.lines().filter(|line| line.contains(SENTINEL)) {
                    assert!(
                        line.to_lowercase().starts_with("authorization: bearer "),
                        "{}: {line}",
                        case.name
                    );
                }
            }
        }
    }

    /// The text of every file under `dir`, read as bytes so a database counts.
    fn text_under(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(text_under(&path));
            } else if let Ok(bytes) = std::fs::read(&path) {
                found.push((path, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
        found
    }

    #[test]
    fn the_token_is_in_no_error_message_table_row_or_file() {
        for case in cases() {
            // Arrange
            let clock = FakeClock::at(NOW);
            let db = case.source.home.join("usage").join("usage.db");
            let conn = crate::db::open_db(&db).unwrap();

            // Act
            let result = case.source.try_read(clock.as_ref());
            if let Ok(rows) = &result {
                for row in rows {
                    crate::limits::store::insert(&conn, row).unwrap();
                }
            }

            // Assert
            if let Err(error) = &result {
                assert!(!format!("{error:?}").contains(SENTINEL), "{}", case.name);
                assert!(!error.to_string().contains(SENTINEL), "{}", case.name);
            }
            let table = format!("{:?}", crate::limits::store::fresh_rows(&conn, ID, NOW));
            assert!(!table.contains(SENTINEL), "{}", case.name);
            for (path, text) in text_under(&case.source.home) {
                assert!(
                    !text.contains(SENTINEL),
                    "{}: {}",
                    case.name,
                    path.display()
                );
            }
        }
    }

    #[test]
    fn the_good_call_really_sent_the_token_so_the_checks_above_are_not_empty() {
        // Arrange
        let case = cases().remove(0);

        // Act
        let rows = case.source.try_read(FakeClock::at(NOW).as_ref());

        // Assert
        assert_eq!(rows.map(|rows| rows.len()), Ok(2));
        let requests = case.server.requests();
        assert!(requests[0].contains(SENTINEL));
    }
}
