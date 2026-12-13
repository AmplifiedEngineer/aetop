// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The one HTTP client of the program: a `ureq` agent with named timeouts, a
//! scheme policy and an injected proxy setting.

use std::collections::HashMap;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Proxy};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const OVERALL_TIMEOUT: Duration = Duration::from_secs(30);
const HTTPS_PREFIX: &str = "https://";
const LOOPBACK_HTTP_PREFIX: &str = "http://127.0.0.1";

/// Which URLs the client may fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemePolicy {
    /// Production: https only, for the request and for every redirect.
    HttpsOnly,
    /// Tests: https, and plain http to 127.0.0.1 so a local server can stand in.
    LoopbackHttp,
}

/// The proxy to send requests through, as plain data so a test can pass one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxySetting {
    pub url: String,
    pub no_proxy: Vec<String>,
}

const PROXY_VARS: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
const NO_PROXY_VARS: [&str; 2] = ["NO_PROXY", "no_proxy"];

/// The first non-empty value among `names`, in order.
fn first_set<'a>(vars: &'a HashMap<String, String>, names: &[&str]) -> Option<&'a String> {
    names
        .iter()
        .find_map(|name| vars.get(*name).filter(|v| !v.is_empty()))
}

/// Reads the proxy from `HTTPS_PROXY` and `NO_PROXY` in `vars`, falling back
/// to the lower case names and then `ALL_PROXY` as curl does. An unset or
/// empty proxy means none.
pub fn proxy_from_env(vars: &HashMap<String, String>) -> Option<ProxySetting> {
    let url = first_set(vars, &PROXY_VARS)?;
    let no_proxy = first_set(vars, &NO_PROXY_VARS)
        .map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(ProxySetting {
        url: url.clone(),
        no_proxy,
    })
}

/// The proxy setting of the running process, read once by the caller.
pub fn proxy_from_process_env() -> Option<ProxySetting> {
    proxy_from_env(&std::env::vars().collect())
}

impl ProxySetting {
    fn to_ureq(&self) -> Result<Proxy, ureq::Error> {
        let parsed = Proxy::new(&self.url)?;
        let mut builder = Proxy::builder(parsed.protocol())
            .host(parsed.host())
            .port(parsed.port());
        if let Some(user) = parsed.username() {
            builder = builder.username(user);
        }
        if let Some(password) = parsed.password() {
            builder = builder.password(password);
        }
        for entry in &self.no_proxy {
            builder = builder.no_proxy(entry);
        }
        builder.build()
    }
}

/// Whether an agent follows redirects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirects {
    /// ureq's default limit.
    Follow,
    /// A 3xx answer comes back as it is, with no second request.
    Off,
}

/// Whether `policy` allows a request to `url`.
pub fn scheme_allows(policy: SchemePolicy, url: &str) -> bool {
    url.starts_with(HTTPS_PREFIX)
        || (policy == SchemePolicy::LoopbackHttp
            && url
                .strip_prefix(LOOPBACK_HTTP_PREFIX)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/'])))
}

/// The one place an agent is built: named timeouts, the scheme policy, the
/// proxy and the redirect rule are set here for every caller. Fails when a
/// proxy is given but does not parse, so a request never goes around it.
pub fn build_agent(
    policy: SchemePolicy,
    proxy: Option<ProxySetting>,
    redirects: Redirects,
    overall_timeout: Duration,
) -> Result<Agent, String> {
    // The platform verifier trusts what the system trusts, so a proxy
    // that intercepts TLS with a company root works as it does for curl.
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let proxy = proxy
        .map(|setting| {
            setting
                .to_ureq()
                .map_err(|e| format!("the proxy setting is not valid: {e}"))
        })
        .transpose()?;
    let builder = Agent::config_builder()
        .proxy(proxy)
        .https_only(policy == SchemePolicy::HttpsOnly)
        .tls_config(tls)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(READ_TIMEOUT))
        .timeout_recv_body(Some(READ_TIMEOUT))
        .timeout_global(Some(overall_timeout));
    let builder = match redirects {
        Redirects::Follow => builder,
        Redirects::Off => builder.max_redirects(0),
    };
    Ok(Agent::new_with_config(builder.build()))
}

pub struct Client {
    agent: Agent,
    policy: SchemePolicy,
}

impl Client {
    /// Fails when a proxy is given but does not parse, so a bad setting never
    /// sends a request around the proxy the user asked for.
    pub fn new(policy: SchemePolicy, proxy: Option<ProxySetting>) -> Result<Client, String> {
        Ok(Client {
            agent: build_agent(policy, proxy, Redirects::Follow, OVERALL_TIMEOUT)?,
            policy,
        })
    }

    fn allows(&self, url: &str) -> bool {
        scheme_allows(self.policy, url)
    }

    /// Fetches `url` as text, refusing a body longer than `max_bytes`. A
    /// status of 400 or more is an error.
    pub fn get_text(&self, url: &str, max_bytes: u64) -> Result<String, String> {
        if !self.allows(url) {
            return Err(format!("the scheme policy does not allow {url}"));
        }
        self.agent
            .get(url)
            .call()
            .map_err(|e| format!("request to {url} failed: {e}"))?
            .body_mut()
            .with_config()
            .limit(max_bytes)
            .read_to_string()
            .map_err(|e| format!("cannot read the answer from {url}: {e}"))
    }
}

#[cfg(test)]
pub(crate) mod test_server {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{channel, Receiver};

    /// Serves one canned answer on a free loopback port. The receiver yields
    /// the request head the server saw.
    pub(crate) fn serve(status: u16, body: &str) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/prices.json", listener.local_addr().unwrap());
        let (sender, seen) = channel();
        let body = body.to_string();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let _ = sender.send(String::from_utf8_lossy(&head).into_owned());
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes());
        });
        (url, seen)
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::serve;
    use super::*;
    use std::collections::HashMap;

    const LIMIT: u64 = 1_000_000;

    #[test]
    fn the_production_policy_rejects_an_http_url_without_connecting() {
        // Arrange
        let (url, seen) = serve(200, "ok");
        let client = Client::new(SchemePolicy::HttpsOnly, None).unwrap();

        // Act
        let result = client.get_text(&url, LIMIT);

        // Assert
        let message = result.unwrap_err();
        assert!(
            message.starts_with("the scheme policy does not allow"),
            "{message}"
        );
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn an_https_only_agent_refuses_plain_http_without_connecting() {
        // Arrange
        let (url, seen) = serve(200, "ok");
        let agent = build_agent(
            SchemePolicy::HttpsOnly,
            None,
            Redirects::Follow,
            OVERALL_TIMEOUT,
        )
        .unwrap();

        // Act
        let result = agent.get(&url).call();

        // Assert
        assert!(
            matches!(result, Err(ureq::Error::RequireHttpsOnly(_))),
            "{result:?}"
        );
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn a_client_given_a_proxy_sends_the_request_through_it() {
        // Arrange
        let (proxy_url, seen) = serve(502, "");
        let proxy = ProxySetting {
            url: proxy_url.trim_end_matches("/prices.json").to_string(),
            no_proxy: Vec::new(),
        };
        let client = Client::new(SchemePolicy::LoopbackHttp, Some(proxy)).unwrap();

        // Act
        let result = client.get_text("http://127.0.0.1:9/prices.json", LIMIT);

        // Assert
        assert!(result.is_err());
        let head = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head.starts_with("CONNECT 127.0.0.1:9 "), "{head}");
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn https_proxy_and_no_proxy_values_map_to_the_proxy_setting() {
        // Arrange
        let vars = env(&[
            ("HTTPS_PROXY", "http://proxy.corp:3128"),
            ("NO_PROXY", "localhost, .corp.example"),
        ]);

        // Act
        let setting = proxy_from_env(&vars);

        // Assert
        assert_eq!(
            setting,
            Some(ProxySetting {
                url: "http://proxy.corp:3128".to_string(),
                no_proxy: vec!["localhost".to_string(), ".corp.example".to_string()],
            })
        );
    }

    #[test]
    fn lower_case_names_are_read_when_the_upper_case_ones_are_unset() {
        // Arrange
        let vars = env(&[
            ("https_proxy", "http://proxy.corp:3128"),
            ("no_proxy", "localhost"),
        ]);

        // Act
        let setting = proxy_from_env(&vars);

        // Assert
        assert_eq!(
            setting,
            Some(ProxySetting {
                url: "http://proxy.corp:3128".to_string(),
                no_proxy: vec!["localhost".to_string()],
            })
        );
    }

    #[test]
    fn the_upper_case_name_wins_over_the_lower_case_one() {
        // Arrange
        let vars = env(&[
            ("HTTPS_PROXY", "http://upper:3128"),
            ("https_proxy", "http://lower:3128"),
        ]);

        // Act
        let setting = proxy_from_env(&vars);

        // Assert
        assert_eq!(
            setting.map(|s| s.url),
            Some("http://upper:3128".to_string())
        );
    }

    #[test]
    fn all_proxy_is_used_after_the_https_names() {
        // Arrange
        let vars = env(&[("all_proxy", "http://all:3128")]);
        let both = env(&[
            ("all_proxy", "http://all:3128"),
            ("https_proxy", "http://https:3128"),
        ]);

        // Act
        let fallback = proxy_from_env(&vars);
        let preferred = proxy_from_env(&both);

        // Assert
        assert_eq!(fallback.map(|s| s.url), Some("http://all:3128".to_string()));
        assert_eq!(
            preferred.map(|s| s.url),
            Some("http://https:3128".to_string())
        );
    }

    #[test]
    fn a_proxy_that_does_not_parse_is_an_error() {
        // Arrange
        let proxy = ProxySetting {
            url: "not a proxy url".to_string(),
            no_proxy: Vec::new(),
        };

        // Act
        let result = Client::new(SchemePolicy::HttpsOnly, Some(proxy));

        // Assert
        let error = result.err().unwrap();
        assert!(error.contains("the proxy setting is not valid"), "{error}");
    }

    #[test]
    fn a_body_over_the_limit_is_an_error() {
        // Arrange
        let (url, _) = serve(200, &"x".repeat(64));
        let client = Client::new(SchemePolicy::LoopbackHttp, None).unwrap();

        // Act
        let result = client.get_text(&url, 16);

        // Assert
        let error = result.unwrap_err();
        assert!(error.contains("cannot read the answer from"), "{error}");
    }

    #[test]
    fn a_server_error_status_names_the_url() {
        // Arrange
        let (url, _) = serve(500, "boom");
        let client = Client::new(SchemePolicy::LoopbackHttp, None).unwrap();

        // Act
        let result = client.get_text(&url, LIMIT);

        // Assert
        let error = result.unwrap_err();
        assert!(
            error.starts_with(&format!("request to {url} failed")),
            "{error}"
        );
        assert!(error.contains("500"), "{error}");
    }

    #[test]
    fn no_proxy_setting_means_no_proxy() {
        // Arrange
        let vars = env(&[("NO_PROXY", "localhost"), ("HTTPS_PROXY", "")]);

        // Act
        let setting = proxy_from_env(&vars);

        // Assert
        assert_eq!(setting, None);
    }
}
