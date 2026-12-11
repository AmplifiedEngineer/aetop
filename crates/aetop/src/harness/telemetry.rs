// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! How a harness turns the OTLP bodies it posts into telemetry rows.

use super::registry;
use crate::otlp::Parsed;
use crate::telemetry_db::TelemetryMetric;

/// Reads one harness's OTLP JSON bodies. The collector hands every body to
/// every harness, so a body with nothing this harness sends decodes to no rows.
pub trait TelemetryDecoder {
    /// The rows of one logs body.
    fn decode_logs(&self, body: &[u8], now: i64) -> Result<Parsed, String>;

    /// The counter points of one metrics body. Most harnesses send none that
    /// can be joined to a session.
    fn decode_metrics(&self, _body: &[u8], _now: i64) -> Result<Vec<TelemetryMetric>, String> {
        Ok(Vec::new())
    }
}

/// The rows every registered harness reads from one logs body.
pub fn decode_logs(body: &[u8], now: i64) -> Result<Parsed, String> {
    let mut rows = Parsed::default();
    for harness in registry() {
        let read = harness.telemetry().decode_logs(body, now)?;
        rows.requests.extend(read.requests);
        rows.tools.extend(read.tools);
        rows.errors.extend(read.errors);
    }
    Ok(rows)
}

/// The counter points every registered harness reads from one metrics body.
pub fn decode_metrics(body: &[u8], now: i64) -> Result<Vec<TelemetryMetric>, String> {
    let mut points = Vec::new();
    for harness in registry() {
        points.extend(harness.telemetry().decode_metrics(body, now)?);
    }
    Ok(points)
}
