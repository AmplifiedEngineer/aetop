// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `env` keys that point Claude Code's telemetry at aetop's collector.

use crate::collector::State;

pub const ENDPOINT_KEY: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
const LOGS_ENDPOINT_KEY: &str = "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT";
const METRICS_ENDPOINT_KEY: &str = "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT";
const LOGS_HEADERS_KEY: &str = "OTEL_EXPORTER_OTLP_LOGS_HEADERS";
const METRICS_HEADERS_KEY: &str = "OTEL_EXPORTER_OTLP_METRICS_HEADERS";
const LOGS_PROTOCOL_KEY: &str = "OTEL_EXPORTER_OTLP_LOGS_PROTOCOL";
const METRICS_PROTOCOL_KEY: &str = "OTEL_EXPORTER_OTLP_METRICS_PROTOCOL";
const LOGS_PATH: &str = "/v1/logs";
const METRICS_PATH: &str = "/v1/metrics";
const PROTOCOL: &str = "http/json";
const HEADERS_KEY: &str = "OTEL_EXPORTER_OTLP_HEADERS";

const BEARER_PREFIX: &str = "authorization=Bearer ";

/// The keys that can send telemetry somewhere else.
pub const ENDPOINT_KEYS: [&str; 3] = [ENDPOINT_KEY, LOGS_ENDPOINT_KEY, METRICS_ENDPOINT_KEY];
/// The keys that can carry a login for another collector.
pub const HEADER_KEYS: [&str; 3] = [HEADERS_KEY, LOGS_HEADERS_KEY, METRICS_HEADERS_KEY];

/// The per-signal keys win over the general ones, so each one the user has
/// gets the value that keeps that signal on aetop's collector.
pub fn overrides(state: &State) -> Vec<(&'static str, String)> {
    let endpoint = loopback_endpoint(state.port);
    let headers = format!("{BEARER_PREFIX}{}", state.token);
    vec![
        (LOGS_ENDPOINT_KEY, format!("{endpoint}{LOGS_PATH}")),
        (METRICS_ENDPOINT_KEY, format!("{endpoint}{METRICS_PATH}")),
        (LOGS_HEADERS_KEY, headers.clone()),
        (METRICS_HEADERS_KEY, headers),
        (LOGS_PROTOCOL_KEY, PROTOCOL.to_string()),
        (METRICS_PROTOCOL_KEY, PROTOCOL.to_string()),
    ]
}

/// The endpoint of a collector on this machine at `port`.
pub fn loopback_endpoint(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Every key aetop wants in `env` for the collector at `state`.
pub fn wanted(state: &State) -> Vec<(&'static str, String)> {
    vec![
        ("CLAUDE_CODE_ENABLE_TELEMETRY", "1".to_string()),
        ("OTEL_LOGS_EXPORTER", "otlp".to_string()),
        ("OTEL_METRICS_EXPORTER", "otlp".to_string()),
        ("OTEL_TRACES_EXPORTER", "none".to_string()),
        ("OTEL_EXPORTER_OTLP_PROTOCOL", PROTOCOL.to_string()),
        (ENDPOINT_KEY, loopback_endpoint(state.port)),
        (HEADERS_KEY, format!("{BEARER_PREFIX}{}", state.token)),
        ("OTEL_METRICS_INCLUDE_ACCOUNT_UUID", "false".to_string()),
        ("OTEL_LOG_TOOL_DETAILS", "1".to_string()),
    ]
}
