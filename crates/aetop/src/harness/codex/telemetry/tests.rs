// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The bodies are the scrubbed Codex capture, or a body built to carry one
//! `response.completed` record.

use serde_json::{json, Value};

use super::*;
use crate::pricing::{self, Tokens};
use crate::telemetry_db::TelemetryRequest;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../../tests/fixtures/codex-otlp/default/",
            $name
        ))
    };
}

const STARTUP_REPLY: &[u8] = fixture!("0004-v1-logs.body");
const FIRST_REPLY: &[u8] = fixture!("0008-v1-logs.body");
const SECOND_REPLY: &[u8] = fixture!("0009-v1-logs.body");
const SESSION: &str = "uuid-1______________________________";
const NOW: i64 = 5;

fn text(key: &str, value: &str) -> Value {
    json!({"key": key, "value": {"stringValue": value}})
}

fn count(key: &str, value: u64) -> Value {
    json!({"key": key, "value": {"intValue": value.to_string()}})
}

/// A logs body with one record carrying `attributes`.
fn body(attributes: Vec<Value>) -> Vec<u8> {
    json!({"resourceLogs": [{"scopeLogs": [{"logRecords": [{
        "timeUnixNano": "0",
        "attributes": attributes
    }]}]}]})
    .to_string()
    .into_bytes()
}

fn completed(extra: Vec<Value>) -> Vec<u8> {
    let mut attributes = vec![
        text("event.name", "codex.sse_event"),
        text("event.kind", "response.completed"),
        text("conversation.id", "session-1"),
        text("event.timestamp", "2026-12-11T07:41:30.313Z"),
        text("model", "gpt-6-luna"),
    ];
    attributes.extend(extra);
    body(attributes)
}

fn decode(bytes: &[u8]) -> Vec<TelemetryRequest> {
    CodexDecoder
        .decode_logs(bytes, NOW)
        .expect("the body decodes")
        .requests
}

#[test]
fn a_response_completed_maps_each_token_field_to_its_usage_column() {
    // Arrange
    let input = completed(vec![
        text("input_token_count", "100"),
        count("output_token_count", 40),
        count("cached_token_count", 30),
        count("reasoning_token_count", 10),
        text("model_reasoning_effort", "low"),
    ]);

    // Act
    let rows = decode(&input);

    // Assert
    let tokens = Tokens {
        input: 70,
        output: 40,
        cache_read: 30,
        ..Tokens::default()
    };
    let expected = TelemetryRequest {
        agent: crate::harness::codex::ID.to_string(),
        session_id: "session-1".into(),
        request_id: "2026-12-11T07:41:30.313Z".into(),
        timestamp: 1_796_974_890,
        model: "gpt-6-luna".into(),
        effort: "low".into(),
        input_tokens: 70,
        output_tokens: 40,
        cache_read_tokens: 30,
        cost_usd: pricing::cost_usd("gpt-6-luna", &tokens).expect("the model is priced"),
        ..TelemetryRequest::default()
    };
    assert_eq!(rows, vec![expected]);
}

#[test]
fn the_capture_gives_one_row_per_response_completed_and_none_for_other_events() {
    // Arrange
    let bodies = [STARTUP_REPLY, FIRST_REPLY, SECOND_REPLY];

    // Act
    let rows: Vec<TelemetryRequest> = bodies.iter().flat_map(|b| decode(b)).collect();

    // Assert
    let counts: Vec<(u64, u64, u64)> = rows
        .iter()
        .map(|r| (r.input_tokens, r.output_tokens, r.cache_read_tokens))
        .collect();
    assert_eq!(counts, [(2, 0, 0), (20_194, 33, 0), (282, 5, 19_968)]);
    assert!(rows.iter().all(|r| r.session_id == SESSION));
    let requests: std::collections::BTreeSet<&str> =
        rows.iter().map(|r| r.request_id.as_str()).collect();
    assert_eq!(requests.len(), 3, "each reply has a key of its own");
}

#[test]
fn a_record_that_repeats_token_counts_but_is_not_a_completed_reply_gives_no_row() {
    // Arrange
    let repeated = body(vec![
        text("event.name", "codex.guardian_probe_comparison"),
        text("conversation.id", "session-1"),
        text("input_token_count", "20194"),
        text("output_token_count", "33"),
    ]);
    let other_kind = completed(vec![]);
    let other_kind = String::from_utf8(other_kind)
        .expect("UTF-8")
        .replace("response.completed", "response.output_item.done");

    // Act
    let rows = [decode(&repeated), decode(other_kind.as_bytes())].concat();

    // Assert
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn the_metrics_body_and_a_body_with_no_reply_give_no_rows() {
    // Arrange
    let metrics = fixture!("0011-v1-metrics.body");
    let startup = fixture!("0001-v1-logs.body");

    // Act
    let points = CodexDecoder.decode_metrics(metrics, NOW).expect("decodes");
    let rows = decode(startup);

    // Assert
    assert!(points.is_empty());
    assert!(rows.is_empty());
}

#[test]
fn an_id_or_model_with_unsafe_characters_is_dropped_and_a_row_without_a_session_is_skipped() {
    // Arrange
    let unsafe_model = completed(vec![text("model", "gpt 6 \"x\" a@b.c")]);
    let unsafe_session = String::from_utf8(completed(vec![]))
        .expect("UTF-8")
        .replace("session-1", "someone@example.com");

    // Act
    let by_model = decode(&unsafe_model);
    let by_session = decode(unsafe_session.as_bytes());

    // Assert
    assert_eq!(by_model[0].model, "");
    assert!(by_session.is_empty());
}

#[test]
fn a_body_that_is_not_otlp_json_is_an_error() {
    // Act
    let result = CodexDecoder.decode_logs(b"nope", NOW);

    // Assert
    assert!(result.is_err());
}

#[test]
fn cached_tokens_above_input_are_clamped_to_the_input() {
    // Arrange
    let input = completed(vec![
        count("input_token_count", 10),
        count("output_token_count", 4),
        count("cached_token_count", 25),
    ]);

    // Act
    let rows = decode(&input);

    // Assert
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].input_tokens, 0);
    assert_eq!(rows[0].cache_read_tokens, 10);
    assert_eq!(rows[0].output_tokens, 4);
}

#[test]
fn a_response_completed_without_a_timestamp_makes_no_row() {
    // Arrange
    let input = body(vec![
        text("event.name", "codex.sse_event"),
        text("event.kind", "response.completed"),
        text("conversation.id", "session-1"),
        text("model", "gpt-6-luna"),
        count("input_token_count", 10),
    ]);

    // Act
    let rows = decode(&input);

    // Assert
    assert!(rows.is_empty());
}

#[test]
fn a_timestamp_that_does_not_parse_falls_back_to_now_and_stays_the_key() {
    // Arrange
    let input = body(vec![
        text("event.name", "codex.sse_event"),
        text("event.kind", "response.completed"),
        text("conversation.id", "session-1"),
        text("event.timestamp", "not-a-time"),
        text("model", "gpt-6-luna"),
    ]);

    // Act
    let rows = decode(&input);

    // Assert
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].timestamp, NOW);
    assert_eq!(rows[0].request_id, "not-a-time");
}
