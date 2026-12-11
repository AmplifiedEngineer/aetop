// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Claude Code's OTLP bodies, read by `otlp`.

use super::ID;
use crate::harness::telemetry::TelemetryDecoder;
use crate::otlp::{self, Parsed};
use crate::telemetry_db::TelemetryMetric;

pub struct ClaudeCodeDecoder;

impl TelemetryDecoder for ClaudeCodeDecoder {
    fn decode_logs(&self, body: &[u8], now: i64) -> Result<Parsed, String> {
        let mut rows = otlp::parse_events(body, now)?;
        rows.requests
            .iter_mut()
            .for_each(|request| request.agent = ID.to_string());
        Ok(rows)
    }

    fn decode_metrics(&self, body: &[u8], now: i64) -> Result<Vec<TelemetryMetric>, String> {
        otlp::parse_metrics(body, now)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::harness::claude_code::ID;
    use crate::otlp;

    const NOW: i64 = 5;

    fn text(key: &str, value: &str) -> serde_json::Value {
        json!({"key": key, "value": {"stringValue": value}})
    }

    fn count(key: &str, value: u64) -> serde_json::Value {
        json!({"key": key, "value": {"intValue": value.to_string()}})
    }

    /// One `api_request`, one `tool_result` and one `api_error`, the three
    /// events `otlp` reads, plus a record it skips.
    fn logs_body() -> Vec<u8> {
        let record = |attributes: Vec<serde_json::Value>| json!({"timeUnixNano": "1760000000000000000", "attributes": attributes});
        json!({"resourceLogs": [{"scopeLogs": [{"logRecords": [
            record(vec![
                text("event.name", "api_request"),
                text("session.id", "sess-1"),
                text("request_id", "req_1"),
                text("model", "claude-opus-5"),
                count("input_tokens", 10),
                count("output_tokens", 20),
                count("cache_read_tokens", 30),
                json!({"key": "cost_usd", "value": {"doubleValue": 0.5}}),
            ]),
            record(vec![
                text("event.name", "tool_result"),
                text("session.id", "sess-1"),
                text("tool_name", "Bash"),
                text("tool_use_id", "toolu_1"),
            ]),
            record(vec![
                text("event.name", "api_error"),
                text("session.id", "sess-1"),
                count("status_code", 529),
                count("event.sequence", 39),
            ]),
            record(vec![text("event.name", "user_prompt")]),
        ]}]}]})
        .to_string()
        .into_bytes()
    }

    fn metrics_body() -> Vec<u8> {
        br#"{"resourceMetrics":[{"scopeMetrics":[{"metrics":[{"name":"claude_code.active_time.total","sum":{"aggregationTemporality":1,"dataPoints":[{"startTimeUnixNano":"1","timeUnixNano":"2000000000","asDouble":9,"attributes":[{"key":"session.id","value":{"stringValue":"s1"}},{"key":"type","value":{"stringValue":"user"}}]}]}}]}]}]}"#.to_vec()
    }

    #[test]
    fn the_wrapper_gives_the_rows_of_otlp_with_the_agent_named() {
        // Arrange
        let body = logs_body();
        let mut expected = otlp::parse_events(&body, NOW).expect("otlp decodes");
        expected
            .requests
            .iter_mut()
            .for_each(|r| r.agent = ID.to_string());

        // Act
        let rows = ClaudeCodeDecoder.decode_logs(&body, NOW).expect("decodes");

        // Assert
        assert_eq!(rows.requests.len(), 1);
        assert_eq!(rows.tools.len(), 1);
        assert_eq!(rows.errors.len(), 1);
        assert_eq!(rows, expected);
    }

    #[test]
    fn the_wrapper_gives_the_metric_points_of_otlp() {
        // Arrange
        let body = metrics_body();
        let expected = otlp::parse_metrics(&body, NOW).expect("otlp decodes");

        // Act
        let points = ClaudeCodeDecoder
            .decode_metrics(&body, NOW)
            .expect("decodes");

        // Assert
        assert_eq!(points.len(), 1);
        assert_eq!(points, expected);
    }

    #[test]
    fn the_wrapper_refuses_what_otlp_refuses() {
        // Act
        let logs = ClaudeCodeDecoder.decode_logs(b"nope", NOW);
        let metrics = ClaudeCodeDecoder.decode_metrics(b"nope", NOW);

        // Assert
        assert_eq!(
            logs.unwrap_err(),
            otlp::parse_events(b"nope", NOW).unwrap_err()
        );
        assert_eq!(
            metrics.unwrap_err(),
            otlp::parse_metrics(b"nope", NOW).unwrap_err()
        );
    }
}
