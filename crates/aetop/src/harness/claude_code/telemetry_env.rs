// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The `env` keys that point Claude Code's telemetry at aetop's collector.

use crate::collector::State;

pub const ENDPOINT_KEY: &str = "OTEL_EXPORTER_OTLP_ENDPOINT";
const HEADERS_KEY: &str = "OTEL_EXPORTER_OTLP_HEADERS";

const BEARER_PREFIX: &str = "authorization=Bearer ";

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
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json".to_string()),
        (ENDPOINT_KEY, loopback_endpoint(state.port)),
        (HEADERS_KEY, format!("{BEARER_PREFIX}{}", state.token)),
        ("OTEL_METRICS_INCLUDE_ACCOUNT_UUID", "false".to_string()),
        ("OTEL_LOG_TOOL_DETAILS", "1".to_string()),
    ]
}
