// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Codex's OTLP bodies. One `codex.sse_event` log record of kind
//! `response.completed` is one model reply. Codex sends no request id and no
//! cost, so the reply's own timestamp is its key and the price table prices
//! the tokens. Codex counts cached tokens inside the input and reasoning
//! tokens inside the output, as its transcripts do, so the row splits the
//! cached part out and reads no reasoning count.
//!
//! Like `otlp`, this reader is an allowlist: only the keys below are read, so
//! tool arguments, results, accounts and emails in the same records never
//! reach a row.

use serde_json::Value;

use super::ID;
use crate::harness::claude_code::source::parse_iso8601_utc;
use crate::harness::telemetry::TelemetryDecoder;
use crate::otlp::{any_value, as_u64, log_records, safe_text, Parsed, MAX_ID_LEN, MAX_NAME_LEN};
use crate::pricing::{self, Tokens};
use crate::telemetry_db::TelemetryRequest;

const SSE_EVENT: &str = "codex.sse_event";
const RESPONSE_COMPLETED: &str = "response.completed";

pub struct CodexDecoder;

impl TelemetryDecoder for CodexDecoder {
    fn decode_logs(&self, body: &[u8], now: i64) -> Result<Parsed, String> {
        let doc: Value = serde_json::from_slice(body).map_err(|e| format!("invalid JSON: {e}"))?;
        let requests = log_records(&doc)?
            .filter_map(|record| record.get("attributes")?.as_array())
            .filter_map(|attributes| reply(attributes, now))
            .collect();
        Ok(Parsed {
            requests,
            ..Parsed::default()
        })
    }
}

#[derive(Default)]
struct Reply {
    event: Option<String>,
    kind: Option<String>,
    session: Option<String>,
    time: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    input: u64,
    output: u64,
    cached: u64,
}

fn read(attributes: &[Value]) -> Reply {
    let mut reply = Reply::default();
    for attribute in attributes {
        let Some(key) = attribute.get("key").and_then(Value::as_str) else {
            continue;
        };
        let Some(value) = attribute.get("value").and_then(any_value) else {
            continue;
        };
        let text = |max| value.as_str().and_then(|t| safe_text(t, max));
        match key {
            "event.name" => reply.event = value.as_str().map(str::to_string),
            "event.kind" => reply.kind = value.as_str().map(str::to_string),
            "conversation.id" => reply.session = text(MAX_ID_LEN),
            "event.timestamp" => reply.time = text(MAX_ID_LEN),
            "model" => reply.model = text(MAX_NAME_LEN),
            "model_reasoning_effort" => reply.effort = text(MAX_NAME_LEN),
            "input_token_count" => reply.input = as_u64(value).unwrap_or(0),
            "output_token_count" => reply.output = as_u64(value).unwrap_or(0),
            "cached_token_count" => reply.cached = as_u64(value).unwrap_or(0),
            _ => {}
        }
    }
    reply
}

fn reply(attributes: &[Value], now: i64) -> Option<TelemetryRequest> {
    let r = read(attributes);
    if r.event.as_deref() != Some(SSE_EVENT) || r.kind.as_deref() != Some(RESPONSE_COMPLETED) {
        return None;
    }
    let cached = r.cached.min(r.input);
    let model = r.model.unwrap_or_default();
    let tokens = Tokens {
        input: r.input - cached,
        output: r.output,
        cache_read: cached,
        ..Tokens::default()
    };
    let request_id = r.time?;
    Some(TelemetryRequest {
        agent: ID.to_string(),
        session_id: r.session?,
        timestamp: parse_iso8601_utc(&request_id).unwrap_or(now),
        request_id,
        effort: r.effort.unwrap_or_default(),
        input_tokens: tokens.input,
        output_tokens: tokens.output,
        cache_read_tokens: tokens.cache_read,
        cost_usd: pricing::cost_usd(&model, &tokens).unwrap_or(0.0),
        model,
        ..TelemetryRequest::default()
    })
}

#[cfg(test)]
mod tests;
