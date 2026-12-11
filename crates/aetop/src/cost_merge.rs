// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Joins telemetry cost onto transcript events, so every view sums the same
//! per request figures.
//!
//! A transcript message and a telemetry request are one API call, and the
//! transcript line carries the `requestId` that the telemetry row calls
//! `request_id`. The join is by (session id, request id), so it is exact.
//!
//! - A request telemetry has a cost for takes that cost. Claude Code computed
//!   it, so it beats the price table estimate.
//! - A request only telemetry saw is added as an event of its own.
//! - A request telemetry missed keeps the estimate from the price table. When
//!   its model has no table price but telemetry priced other requests of that
//!   model, the estimate uses the per token rate learned from them. A model
//!   with neither stays unpriced.
//!
//! Requests are added only once the stored transcript rows have been given
//! their request ids (see `backfill`). A row the backfill could not fill (its
//! transcript is gone, say) stays without one, so a telemetry request with no
//! exact match is also compared with the rows of its session that have none:
//! the same model and token counts mean it is that row, and it is not added.
//! When more than one such row fits, the request is still not added, since
//! counting twice is the worse mistake.

use super::db::{get_watermark, load_transcript_events_of_sessions};
use super::harness::{self, JoinKey};
use super::{CostSource, UsageEvent};
use crate::util::store::{params, Connection};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Set by the backfill that filled `request_id` on rows stored before it.
pub const REQUEST_ID_BACKFILL_MARKER: &str = "backfill:request-id-v1";

/// A rate is learned from at least this many priced telemetry requests.
const LEARN_MIN_REQUESTS: i64 = 3;
/// How a model's token kinds weigh against one input token when a rate is
/// learned: output costs 5 times, a cache write 1.25 times and a cache read
/// a tenth, the ratios of the published Claude and GPT prices.
const OUTPUT_WEIGHT: f64 = 5.0;
const CACHE_WRITE_WEIGHT: f64 = 1.25;
const CACHE_READ_WEIGHT: f64 = 0.1;

/// Which events the merge was asked about.
#[derive(Debug, Clone, Copy)]
pub enum Extent<'a> {
    /// Every event.
    All,
    /// Events from this time on.
    Since(i64),
    /// Every event of these sessions.
    Sessions(&'a [String]),
    /// A handful of events picked by time. Costs are replaced but no request
    /// is added, since the rest of the window is not loaded.
    Picked,
}

fn weighted(e: &UsageEvent) -> f64 {
    e.input_tokens as f64
        + e.output_tokens as f64 * OUTPUT_WEIGHT
        + e.cache_creation_tokens as f64 * CACHE_WRITE_WEIGHT
        + e.cache_read_tokens as f64 * CACHE_READ_WEIGHT
}

/// Replaces estimated costs with telemetry costs, adds requests only telemetry
/// saw and learns rates for models the price table lacks. The result is sorted
/// oldest first, like the loaders' own order, except for `Picked`. Each
/// registered harness is merged by its own join key.
pub fn merge(
    conn: &Connection,
    events: Vec<UsageEvent>,
    extent: Extent<'_>,
) -> Result<Vec<UsageEvent>, String> {
    let harnesses = harness::registry();
    let joins: Vec<(&str, JoinKey)> = harnesses.iter().map(|h| (h.id(), h.join_key())).collect();
    merge_with(conn, events, extent, &joins)
}

/// `merge` for the given `(agent, join key)` pairs.
pub(crate) fn merge_with(
    conn: &Connection,
    mut events: Vec<UsageEvent>,
    extent: Extent<'_>,
    joins: &[(&str, JoinKey)],
) -> Result<Vec<UsageEvent>, String> {
    if !telemetry_exists(conn) {
        return Ok(events);
    }
    for &(agent, join_key) in joins {
        match join_key {
            JoinKey::SessionRequest => apply_telemetry_costs(conn, &mut events, agent)?,
            JoinKey::None => apply_session_costs(conn, &mut events, agent)?,
        }
    }
    apply_learned_rates(conn, &mut events)?;
    let from = match extent {
        Extent::Picked => return Ok(events),
        Extent::All => i64::MIN,
        Extent::Since(t) => t,
        Extent::Sessions(_) => events.iter().map(|e| e.timestamp).min().unwrap_or(i64::MAX),
    };
    // An unreadable marker counts as not done: nothing is added.
    if get_watermark(conn, REQUEST_ID_BACKFILL_MARKER).unwrap_or(0) > 0 {
        let wanted = match extent {
            Extent::Sessions(ids) => Some(ids),
            _ => None,
        };
        for &(agent, _) in joins.iter().filter(|j| j.1 == JoinKey::SessionRequest) {
            let (added, orphan_costs) = telemetry_only(conn, from, wanted, &events, agent)?;
            for event in &mut events {
                if let Some(cost) = orphan_costs.get(&event.event_id) {
                    event.cost_usd = *cost;
                    event.unpriced = false;
                    event.cost_source = CostSource::Telemetry;
                }
            }
            events.extend(added);
        }
        events.sort_by(|a, b| (a.timestamp, &a.event_id).cmp(&(b.timestamp, &b.event_id)));
    }
    Ok(events)
}

fn telemetry_exists(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM telemetry_requests)",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Telemetry is the small side, so it drives the join and each row looks its
/// transcript row up by (session, request). Left to itself SQLite walks every
/// stored message instead, which took 20 seconds on 270 thousand rows.
const COST_JOIN_SQL: &str = "SELECT u.event_id, t.cost_usd
     FROM telemetry_requests t
     CROSS JOIN usage_events u INDEXED BY usage_events_by_request
       ON u.session_id = t.session_id AND u.request_id = t.request_id
     WHERE u.timestamp BETWEEN ?1 AND ?2 AND u.request_id != '' AND t.cost_usd > 0";

fn apply_telemetry_costs(
    conn: &Connection,
    events: &mut [UsageEvent],
    agent: &str,
) -> Result<(), String> {
    let (Some(first), Some(last)) = (
        events.iter().map(|e| e.timestamp).min(),
        events.iter().map(|e| e.timestamp).max(),
    ) else {
        return Ok(());
    };
    let mut stmt = conn
        .prepare(COST_JOIN_SQL)
        .map_err(|e| format!("failed to prepare the telemetry cost join: {e}"))?;
    let costs: HashMap<String, f64> = stmt
        .query_map(params![first, last], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| format!("failed to read telemetry costs: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("failed to read a telemetry cost: {e}"))?;
    for event in events.iter_mut().filter(|e| e.agent == agent) {
        if let Some(cost) = costs.get(&event.event_id) {
            event.cost_usd = *cost;
            event.unpriced = false;
            event.cost_source = CostSource::Telemetry;
        }
    }
    Ok(())
}

/// One telemetry request of a session, as a turn is compared with it.
pub(crate) struct Batch {
    model: String,
    tokens: [u64; 4],
    cost: f64,
}

fn token_counts(e: &UsageEvent) -> [u64; 4] {
    [
        e.input_tokens,
        e.output_tokens,
        e.cache_creation_tokens,
        e.cache_read_tokens,
    ]
}

/// The telemetry requests of `agent` in `session` that carry a cost, oldest first.
pub(crate) fn session_batches(
    conn: &Connection,
    session: &str,
    agent: &str,
) -> Result<Vec<Batch>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT model, input_tokens, output_tokens, cache_creation_tokens,
                    cache_read_tokens, cost_usd
             FROM telemetry_requests
             WHERE session_id = ?1 AND agent = ?2 AND cost_usd > 0
             ORDER BY timestamp, request_id",
        )
        .map_err(|e| format!("failed to prepare the session telemetry: {e}"))?;
    let rows = stmt
        .query_map([session, agent], |r| {
            let tokens = |i| r.get::<_, i64>(i).map(|n| n.max(0) as u64);
            Ok(Batch {
                model: r.get(0)?,
                tokens: [tokens(1)?, tokens(2)?, tokens(3)?, tokens(4)?],
                cost: r.get(5)?,
            })
        })
        .map_err(|e| format!("failed to read the session telemetry: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("failed to read a session telemetry request: {e}"))
}

/// The cost of the batch each turn answers, in turn order. A batch answers a
/// turn of the same model and token counts and answers one turn only.
pub(crate) fn pair_turns(turns: &[UsageEvent], batches: &[Batch]) -> Vec<Option<f64>> {
    let mut taken = vec![false; batches.len()];
    turns
        .iter()
        .map(|turn| {
            let answer = batches.iter().enumerate().find(|(i, b)| {
                !taken[*i]
                    && b.tokens == token_counts(turn)
                    && crate::pricing::same_model(&b.model, &turn.model)
            })?;
            taken[answer.0] = true;
            Some(answer.1.cost)
        })
        .collect()
}

/// Prices the turns of `agent` from telemetry that shares no id with them. A
/// session takes telemetry only when every one of its turns has a request: a
/// partly covered session keeps its transcript costs, so the two sources are
/// never mixed inside it. A request no turn answers is ignored, since with
/// nothing to join on it cannot be told from another session's.
fn apply_session_costs(
    conn: &Connection,
    events: &mut [UsageEvent],
    agent: &str,
) -> Result<(), String> {
    let sessions: BTreeSet<&str> = events
        .iter()
        .filter(|e| e.agent == agent)
        .map(|e| e.session_id.as_str())
        .collect();
    let mut costs: HashMap<String, f64> = HashMap::new();
    for session in sessions {
        let batches = session_batches(conn, session, agent)?;
        if batches.is_empty() {
            continue;
        }
        let turns = load_transcript_events_of_sessions(conn, &[session.to_string()])?;
        let paired = pair_turns(&turns, &batches);
        if paired.iter().any(Option::is_none) {
            continue;
        }
        for (turn, cost) in turns.iter().zip(paired.into_iter().flatten()) {
            costs.insert(turn.event_id.clone(), cost);
        }
    }
    for event in events.iter_mut().filter(|e| e.agent == agent) {
        if let Some(cost) = costs.get(&event.event_id) {
            event.cost_usd = *cost;
            event.unpriced = false;
            event.cost_source = CostSource::Telemetry;
        }
    }
    Ok(())
}

struct Learned {
    model: String,
    cost: f64,
    weighted_tokens: f64,
    requests: i64,
}

fn learned_rates(conn: &Connection) -> Result<Vec<Learned>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT model, COUNT(*), SUM(cost_usd), SUM(input_tokens), SUM(output_tokens),
                    SUM(cache_creation_tokens), SUM(cache_read_tokens)
             FROM telemetry_requests WHERE cost_usd > 0 GROUP BY model",
        )
        .map_err(|e| format!("failed to prepare the learned rates: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            let tokens = |i| r.get::<_, i64>(i).map(|n| n.max(0) as f64);
            Ok(Learned {
                model: r.get(0)?,
                requests: r.get(1)?,
                cost: r.get(2)?,
                weighted_tokens: tokens(3)?
                    + tokens(4)? * OUTPUT_WEIGHT
                    + tokens(5)? * CACHE_WRITE_WEIGHT
                    + tokens(6)? * CACHE_READ_WEIGHT,
            })
        })
        .map_err(|e| format!("failed to read the learned rates: {e}"))?;
    let mut merged: Vec<Learned> = Vec::new();
    for row in rows {
        let row = row.map_err(|e| format!("failed to read a learned rate: {e}"))?;
        match merged
            .iter_mut()
            .find(|m| crate::pricing::same_model(&m.model, &row.model))
        {
            Some(m) => {
                m.cost += row.cost;
                m.weighted_tokens += row.weighted_tokens;
                m.requests += row.requests;
            }
            None => merged.push(row),
        }
    }
    Ok(merged)
}

fn apply_learned_rates(conn: &Connection, events: &mut [UsageEvent]) -> Result<(), String> {
    let unpriced: BTreeSet<&str> = events
        .iter()
        .filter(|e| e.unpriced)
        .map(|e| e.model.as_str())
        .collect();
    if unpriced.is_empty() {
        return Ok(());
    }
    let learned = learned_rates(conn)?;
    for event in events.iter_mut().filter(|e| e.unpriced) {
        let rate = learned
            .iter()
            .find(|l| crate::pricing::same_model(&l.model, &event.model))
            .filter(|l| l.requests >= LEARN_MIN_REQUESTS && l.weighted_tokens > 0.0)
            .map(|l| l.cost / l.weighted_tokens);
        if let Some(rate) = rate {
            event.cost_usd = rate * weighted(event);
            event.unpriced = false;
            event.cost_source = CostSource::Learned;
        }
    }
    Ok(())
}

/// A stored transcript row that has no request id.
struct Orphan {
    event_id: String,
    session_id: String,
    model: String,
    tokens: [u64; 4],
    taken: bool,
}

fn orphans(conn: &Connection, from: i64, agent: &str) -> Result<Vec<Orphan>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT event_id, session_id, model, input_tokens, output_tokens,
                    cache_creation_tokens, cache_read_tokens
             FROM usage_events
             WHERE request_id = '' AND agent = ?2
               AND session_id IN (SELECT t.session_id FROM telemetry_requests t
                                  WHERE t.timestamp >= ?1 AND t.agent = ?2)",
        )
        .map_err(|e| format!("failed to prepare the rows without a request id: {e}"))?;
    let rows = stmt
        .query_map(params![from, agent], |r| {
            let tokens = |i| r.get::<_, i64>(i).map(|n| n.max(0) as u64);
            Ok(Orphan {
                event_id: r.get(0)?,
                session_id: r.get(1)?,
                model: r.get(2)?,
                tokens: [tokens(3)?, tokens(4)?, tokens(5)?, tokens(6)?],
                taken: false,
            })
        })
        .map_err(|e| format!("failed to read the rows without a request id: {e}"))?;
    rows.collect::<Result<_, _>>()
        .map_err(|e| format!("failed to read a row without a request id: {e}"))
}

/// The telemetry requests no transcript row answers, and the telemetry cost of
/// each row without a request id that exactly one request matched.
fn telemetry_only(
    conn: &Connection,
    from: i64,
    sessions: Option<&[String]>,
    loaded: &[UsageEvent],
    agent: &str,
) -> Result<(Vec<UsageEvent>, BTreeMap<String, f64>), String> {
    let mut by_session: HashMap<String, Vec<Orphan>> = HashMap::new();
    for orphan in orphans(conn, from, agent)? {
        by_session
            .entry(orphan.session_id.clone())
            .or_default()
            .push(orphan);
    }
    let mut homes: HashMap<&str, &UsageEvent> = HashMap::new();
    for event in loaded {
        homes.entry(event.session_id.as_str()).or_insert(event);
    }
    let mut orphan_costs = BTreeMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT t.session_id, t.request_id, t.timestamp, t.model, t.effort,
                    t.input_tokens, t.output_tokens, t.cache_creation_tokens,
                    t.cache_read_tokens, t.cost_usd, t.machine
             FROM telemetry_requests t
             WHERE t.timestamp >= ?1 AND t.agent = ?2 AND t.cost_usd > 0
               AND NOT EXISTS (SELECT 1 FROM usage_events u
                               WHERE u.session_id = t.session_id AND u.request_id = t.request_id)",
        )
        .map_err(|e| format!("failed to prepare the telemetry only requests: {e}"))?;
    let rows = stmt
        .query_map(params![from, agent], |r| {
            let tokens = |i| r.get::<_, i64>(i).map(|n| n.max(0) as u64);
            let session_id: String = r.get(0)?;
            let request_id: String = r.get(1)?;
            Ok(UsageEvent {
                event_id: format!("telemetry:{session_id}:{request_id}"),
                session_id,
                request_id,
                timestamp: r.get(2)?,
                model: r.get(3)?,
                effort: r.get(4)?,
                input_tokens: tokens(5)?,
                output_tokens: tokens(6)?,
                cache_creation_tokens: tokens(7)?,
                cache_read_tokens: tokens(8)?,
                cost_usd: r.get(9)?,
                machine: r.get(10)?,
                agent: agent.to_string(),
                cost_source: CostSource::Telemetry,
                ..UsageEvent::default()
            })
        })
        .map_err(|e| format!("failed to read the telemetry only requests: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let mut event = row.map_err(|e| format!("failed to read a telemetry request: {e}"))?;
        if sessions.is_some_and(|ids| !ids.contains(&event.session_id)) {
            continue;
        }
        let tokens = [
            event.input_tokens,
            event.output_tokens,
            event.cache_creation_tokens,
            event.cache_read_tokens,
        ];
        let fits = |o: &Orphan| {
            !o.taken && o.tokens == tokens && crate::pricing::same_model(&o.model, &event.model)
        };
        let same_session = by_session.get_mut(&event.session_id);
        let matching = same_session
            .as_ref()
            .map_or(0, |rows| rows.iter().filter(|o| fits(o)).count());
        if matching > 0 {
            let first = same_session.and_then(|rows| rows.iter_mut().find(|o| fits(o)));
            if let Some(orphan) = first {
                orphan.taken = true;
                if matching == 1 {
                    orphan_costs.insert(orphan.event_id.clone(), event.cost_usd);
                }
            }
            continue;
        }
        if let Some(known) = homes.get(event.session_id.as_str()) {
            event.account = known.account.clone();
            event.repo = known.repo.clone();
            event.branch = known.branch.clone();
        } else {
            event.account = crate::account::UNKNOWN_ACCOUNT.to_string();
        }
        out.push(event);
    }
    Ok((out, orphan_costs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{load_usage_events, load_usage_events_since, open_db, upsert_usage_event};
    use crate::harness::telemetry::TelemetryDecoder;
    use crate::harness::Harness;
    use crate::telemetry_db::{insert_request, TelemetryRequest};

    fn store(tag: &str) -> Connection {
        let dir = crate::util::scratch_dir(tag);
        open_db(&dir.join("usage.db")).unwrap()
    }

    fn transcript(id: &str, request: &str, ts: i64, model: &str) -> UsageEvent {
        UsageEvent {
            event_id: id.into(),
            request_id: request.into(),
            session_id: "s".into(),
            timestamp: ts,
            account: "a@b.c".into(),
            repo: "repo".into(),
            model: model.into(),
            agent: "claude-code".into(),
            input_tokens: 1_000_000,
            ..UsageEvent::default()
        }
    }

    fn request(id: &str, ts: i64, model: &str, cost: f64) -> TelemetryRequest {
        TelemetryRequest {
            session_id: "s".into(),
            request_id: id.into(),
            timestamp: ts,
            model: model.into(),
            input_tokens: 1_000_000,
            cost_usd: cost,
            ..TelemetryRequest::default()
        }
    }

    fn mark_backfilled(conn: &Connection) {
        crate::db::raise_watermark(conn, REQUEST_ID_BACKFILL_MARKER, 1).unwrap();
    }

    const CODEX: [(&str, JoinKey); 1] = [(crate::harness::codex::ID, JoinKey::None)];

    fn in_memory_store() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE usage_events (
                event_id TEXT PRIMARY KEY, timestamp INTEGER NOT NULL, session_id TEXT NOT NULL,
                account TEXT NOT NULL, model TEXT NOT NULL, effort TEXT NOT NULL,
                repo TEXT NOT NULL, branch TEXT NOT NULL, input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL, cost_usd REAL NOT NULL,
                cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0,
                agent TEXT NOT NULL DEFAULT 'claude-code',
                request_id TEXT NOT NULL DEFAULT '');
             CREATE TABLE usage_watermarks (source TEXT PRIMARY KEY, watermark INTEGER NOT NULL);",
        )
        .unwrap();
        crate::telemetry_db::migrate_up(&conn).unwrap();
        conn
    }

    /// A codex turn of `input_millions` million input tokens, which the table prices at 4 dollars each.
    fn turn(conn: &Connection, id: &str, session: &str, ts: i64, input_millions: u64) {
        let event = UsageEvent {
            event_id: id.into(),
            session_id: session.into(),
            timestamp: ts,
            model: "claude-opus-5-5".into(),
            agent: crate::harness::codex::ID.into(),
            input_tokens: input_millions * 1_000_000,
            ..UsageEvent::default()
        };
        upsert_usage_event(conn, &event).unwrap();
    }

    fn batch(conn: &Connection, id: &str, session: &str, ts: i64, input_millions: u64, cost: f64) {
        let row = TelemetryRequest {
            agent: crate::harness::codex::ID.into(),
            session_id: session.into(),
            input_tokens: input_millions * 1_000_000,
            ..request(id, ts, "claude-opus-5-5", cost)
        };
        insert_request(conn, &row).unwrap();
    }

    fn merged_costs(conn: &Connection, session: &str) -> Vec<(f64, CostSource)> {
        let turns = crate::db::load_transcript_events_of_sessions(conn, &[session.to_string()]);
        merge_with(conn, turns.unwrap(), Extent::All, &CODEX)
            .unwrap()
            .iter()
            .map(|e| (e.cost_usd, e.cost_source))
            .collect()
    }

    #[test]
    fn without_a_join_key_telemetry_of_a_session_with_no_transcript_is_ignored() {
        // Arrange
        let conn = in_memory_store();
        mark_backfilled(&conn);
        turn(&conn, "t1", "s", 100, 1);
        batch(&conn, "b1", "s", 100, 1, 9.5);
        batch(&conn, "ghost", "gone", 150, 1, 3.0);
        let turns = crate::db::load_transcript_events_of_sessions(&conn, &["s".to_string()]);

        // Act
        let merged = merge_with(&conn, turns.unwrap(), Extent::All, &CODEX).unwrap();

        // Assert
        let costs: Vec<_> = merged
            .iter()
            .map(|e| (e.session_id.as_str(), e.cost_usd))
            .collect();
        assert_eq!(costs, vec![("s", 9.5)]);
    }

    #[test]
    fn without_a_join_key_a_session_with_one_turn_missing_reports_the_transcript_cost() {
        // Arrange
        let conn = in_memory_store();
        turn(&conn, "t1", "s", 100, 1);
        turn(&conn, "t2", "s", 200, 2);
        batch(&conn, "b1", "s", 100, 1, 9.5);

        // Act
        let costs = merged_costs(&conn, "s");

        // Assert
        assert_eq!(
            costs,
            vec![(4.0, CostSource::Table), (8.0, CostSource::Table)]
        );
    }

    #[test]
    fn without_a_join_key_a_session_where_every_turn_has_a_batch_reports_the_telemetry_cost() {
        // Arrange
        let conn = in_memory_store();
        turn(&conn, "t1", "s", 100, 1);
        turn(&conn, "t2", "s", 200, 2);
        batch(&conn, "b1", "s", 100, 1, 9.5);
        batch(&conn, "b2", "s", 200, 2, 7.5);

        // Act
        let costs = merged_costs(&conn, "s");

        // Assert
        assert_eq!(
            costs,
            vec![(9.5, CostSource::Telemetry), (7.5, CostSource::Telemetry)]
        );
    }

    const OTHER: &str = "other-agent";
    const TWO_BY_REQUEST: [(&str, JoinKey); 2] = [
        (crate::harness::claude_code::ID, JoinKey::SessionRequest),
        (OTHER, JoinKey::SessionRequest),
    ];

    fn other_request(id: &str, session: &str, ts: i64, cost: f64) -> TelemetryRequest {
        TelemetryRequest {
            agent: OTHER.into(),
            session_id: session.into(),
            ..request(id, ts, "claude-opus-5-5", cost)
        }
    }

    #[test]
    fn with_a_join_key_each_harness_merges_only_its_own_telemetry_rows() {
        // Arrange: each agent has a covered request, an uncovered one and a request only telemetry saw.
        let conn = store("merge-two-agents");
        upsert_usage_event(&conn, &transcript("m1", "r1", 100, "claude-opus-5-5")).unwrap();
        upsert_usage_event(&conn, &transcript("m2", "r2", 200, "claude-opus-5-5")).unwrap();
        let other = |id: &str, request: &str, ts| UsageEvent {
            session_id: "so".into(),
            agent: OTHER.into(),
            ..transcript(id, request, ts, "claude-opus-5-5")
        };
        upsert_usage_event(&conn, &other("o1", "q1", 110)).unwrap();
        upsert_usage_event(&conn, &other("o2", "q2", 210)).unwrap();
        insert_request(&conn, &request("r1", 100, "claude-opus-5-5", 9.5)).unwrap();
        insert_request(&conn, &request("r9", 150, "claude-opus-5-5", 2.0)).unwrap();
        insert_request(&conn, &other_request("q1", "so", 110, 7.5)).unwrap();
        insert_request(&conn, &other_request("q9", "so", 160, 3.0)).unwrap();
        mark_backfilled(&conn);
        let transcripts = crate::db::load_transcript_events_of_sessions(
            &conn,
            &["s".to_string(), "so".to_string()],
        )
        .unwrap();

        // Act
        let merged = merge_with(&conn, transcripts, Extent::All, &TWO_BY_REQUEST).unwrap();

        // Assert
        let rows: Vec<(&str, &str, f64, CostSource)> = merged
            .iter()
            .map(|e| {
                (
                    e.event_id.as_str(),
                    e.agent.as_str(),
                    e.cost_usd,
                    e.cost_source,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("m1", "claude-code", 9.5, CostSource::Telemetry),
                ("o1", OTHER, 7.5, CostSource::Telemetry),
                ("telemetry:s:r9", "claude-code", 2.0, CostSource::Telemetry),
                ("telemetry:so:q9", OTHER, 3.0, CostSource::Telemetry),
                ("m2", "claude-code", 4.0, CostSource::Table),
                ("o2", OTHER, 4.0, CostSource::Table),
            ]
        );
    }

    #[test]
    fn a_batch_of_another_agent_covers_no_codex_turn() {
        // Arrange
        let conn = in_memory_store();
        turn(&conn, "t1", "s", 100, 1);
        let row = TelemetryRequest {
            agent: crate::harness::claude_code::ID.into(),
            ..request("b1", 100, "claude-opus-5-5", 9.5)
        };
        insert_request(&conn, &row).unwrap();

        // Act
        let costs = merged_costs(&conn, "s");

        // Assert
        assert_eq!(costs, vec![(4.0, CostSource::Table)]);
    }

    macro_rules! codex_body {
        ($name:literal) => {
            include_bytes!(concat!("../tests/fixtures/codex-otlp/default/", $name)).as_slice()
        };
    }

    const CODEX_REPLIES: [&[u8]; 3] = [
        codex_body!("0004-v1-logs.body"),
        codex_body!("0008-v1-logs.body"),
        codex_body!("0009-v1-logs.body"),
    ];
    const CODEX_WITHOUT_REPLIES: [&[u8]; 5] = [
        codex_body!("0001-v1-logs.body"),
        codex_body!("0003-v1-logs.body"),
        codex_body!("0006-v1-logs.body"),
        codex_body!("0007-v1-logs.body"),
        codex_body!("0012-v1-logs.body"),
    ];
    const CODEX_METRICS: &[u8] = codex_body!("0011-v1-metrics.body");
    const CAPTURED_SESSION: &str = "uuid-1______________________________";
    const CODEX_MODEL: &str = "gpt-6-luna";

    /// Stores what Codex's decoder reads from `bodies`, with the capture's
    /// session id swapped for `session`.
    fn store_codex_telemetry(conn: &Connection, session: &str, bodies: &[&[u8]]) {
        let decoder = crate::harness::codex::telemetry::CodexDecoder;
        for body in bodies {
            let text = String::from_utf8_lossy(body).replace(CAPTURED_SESSION, session);
            for row in decoder.decode_logs(text.as_bytes(), 0).unwrap().requests {
                insert_request(conn, &row).unwrap();
            }
        }
    }

    /// A Codex turn of the capture: its uncached input, output and cached tokens.
    fn captured_turn(conn: &Connection, id: &str, session: &str, ts: i64, tokens: [u64; 3]) {
        let event = UsageEvent {
            event_id: id.into(),
            session_id: session.into(),
            timestamp: ts,
            model: CODEX_MODEL.into(),
            agent: crate::harness::codex::ID.into(),
            input_tokens: tokens[0],
            output_tokens: tokens[1],
            cache_read_tokens: tokens[2],
            ..UsageEvent::default()
        };
        upsert_usage_event(conn, &event).unwrap();
    }

    fn merged_sources(conn: &Connection, session: &str) -> Vec<CostSource> {
        let turns = crate::db::load_transcript_events_of_sessions(conn, &[session.to_string()]);
        merge(conn, turns.unwrap(), Extent::All)
            .unwrap()
            .iter()
            .map(|e| e.cost_source)
            .collect()
    }

    #[test]
    fn a_codex_session_with_a_decoded_reply_for_every_turn_takes_telemetry() {
        // Arrange: the capture's two turns, and its three replies (the first is startup's).
        let conn = store("merge-codex-covered");
        captured_turn(&conn, "t1", "s", 1_796_974_890, [20_194, 33, 0]);
        captured_turn(&conn, "t2", "s", 1_796_974_891, [282, 5, 19_968]);
        store_codex_telemetry(&conn, "s", &CODEX_REPLIES);

        // Act
        let sources = merged_sources(&conn, "s");

        // Assert
        assert_eq!(sources, vec![CostSource::Telemetry; 2]);
    }

    #[test]
    fn a_codex_session_missing_the_reply_of_one_turn_stays_on_transcripts() {
        // Arrange: a third turn that no reply answers.
        let conn = store("merge-codex-missing");
        captured_turn(&conn, "t1", "s", 1_796_974_890, [20_194, 33, 0]);
        captured_turn(&conn, "t2", "s", 1_796_974_891, [282, 5, 19_968]);
        captured_turn(&conn, "t3", "s", 1_796_974_900, [300, 7, 20_000]);
        store_codex_telemetry(&conn, "s", &CODEX_REPLIES);

        // Act
        let sources = merged_sources(&conn, "s");

        // Assert
        assert_eq!(sources, vec![CostSource::Table; 3]);
    }

    #[test]
    fn a_codex_exec_session_with_no_reply_records_stays_on_transcripts() {
        // Arrange: the logs of the run without its replies, and the metrics body.
        let conn = store("merge-codex-exec");
        captured_turn(&conn, "t1", "s", 1_796_974_890, [20_194, 33, 0]);
        store_codex_telemetry(&conn, "s", &CODEX_WITHOUT_REPLIES);
        let decoders = [
            crate::harness::codex::Codex.telemetry(),
            crate::harness::claude_code::ClaudeCode.telemetry(),
        ];

        // Act
        let points: Vec<_> = decoders
            .iter()
            .flat_map(|d| d.decode_metrics(CODEX_METRICS, 0).unwrap())
            .collect();
        let sources = merged_sources(&conn, "s");

        // Assert
        assert!(points.is_empty(), "no decoder reads Codex's token metric");
        assert_eq!(crate::telemetry_db::count_requests(&conn).unwrap(), 0);
        assert_eq!(sources, vec![CostSource::Table]);
    }

    #[test]
    fn a_request_with_telemetry_cost_takes_it_and_others_keep_the_estimate() {
        let conn = store("merge-override");
        upsert_usage_event(&conn, &transcript("m1", "r1", 100, "claude-opus-5-5")).unwrap();
        upsert_usage_event(&conn, &transcript("m2", "r2", 200, "claude-opus-5-5")).unwrap();
        insert_request(&conn, &request("r1", 100, "claude-opus-5-5", 9.5)).unwrap();

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(events[0].cost_usd, 9.5);
        assert_eq!(events[0].cost_source, CostSource::Telemetry);
        assert_eq!(events[1].cost_usd, 4.0);
        assert_eq!(events[1].cost_source, CostSource::Table);
    }

    #[test]
    fn the_cost_join_walks_telemetry_and_looks_rows_up_by_request() {
        let conn = store("merge-plan");
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {COST_JOIN_SQL}"))
            .unwrap()
            .query_map(params![0, 1], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();

        assert!(plan[0].starts_with("SCAN t"), "{plan:?}");
        assert!(plan[1].contains("usage_events_by_request"), "{plan:?}");
    }

    #[test]
    fn a_zero_telemetry_cost_does_not_beat_the_estimate() {
        let conn = store("merge-zero");
        upsert_usage_event(&conn, &transcript("m1", "r1", 100, "claude-opus-5-5")).unwrap();
        insert_request(&conn, &request("r1", 100, "claude-opus-5-5", 0.0)).unwrap();

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(
            (events[0].cost_usd, events[0].cost_source),
            (4.0, CostSource::Table)
        );
    }

    #[test]
    fn a_request_only_telemetry_saw_is_added_once_the_backfill_is_done() {
        let conn = store("merge-add");
        upsert_usage_event(&conn, &transcript("m1", "r1", 100, "claude-opus-5-5")).unwrap();
        insert_request(&conn, &request("r1", 100, "claude-opus-5-5", 4.0)).unwrap();
        insert_request(&conn, &request("r9", 150, "claude-opus-5-5", 2.0)).unwrap();

        let before = load_usage_events(&conn).unwrap();
        mark_backfilled(&conn);
        let after = load_usage_events(&conn).unwrap();
        let since = load_usage_events_since(&conn, 120).unwrap();

        assert_eq!(
            before.len(),
            1,
            "an old row without its id could double count"
        );
        assert_eq!(after.len(), 2);
        assert_eq!(after[1].event_id, "telemetry:s:r9");
        assert_eq!(after[1].cost_usd, 2.0);
        assert_eq!(after[1].account, "a@b.c", "the session's account is reused");
        assert_eq!(after[1].repo, "repo");
        assert_eq!(since.len(), 1);
    }

    #[test]
    fn a_row_the_backfill_could_not_fill_and_its_telemetry_request_count_once() {
        let conn = store("merge-orphan");
        let mut orphan = transcript("m1", "", 100, "claude-opus-5-5");
        orphan.output_tokens = 7;
        upsert_usage_event(&conn, &orphan).unwrap();
        let mut seen = request("r1", 100, "claude-opus-5-5", 9.0);
        seen.output_tokens = 7;
        insert_request(&conn, &seen).unwrap();
        mark_backfilled(&conn);

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].event_id, "m1");
        assert_eq!(events[0].cost_usd, 9.0, "telemetry still wins");
        assert_eq!(events[0].cost_source, CostSource::Telemetry);
    }

    #[test]
    fn an_orphan_with_other_tokens_or_model_does_not_hide_a_request() {
        let conn = store("merge-orphan-other");
        upsert_usage_event(&conn, &transcript("m1", "", 100, "claude-opus-5-5")).unwrap();
        insert_request(&conn, &request("r1", 100, "claude-sonnet-5-5", 1.0)).unwrap();
        let mut more = request("r2", 110, "claude-opus-5-5", 2.0);
        more.input_tokens = 5;
        insert_request(&conn, &more).unwrap();
        mark_backfilled(&conn);

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(events.len(), 3, "{events:?}");
    }

    #[test]
    fn an_ambiguous_orphan_match_adds_nothing_and_keeps_the_estimate() {
        let conn = store("merge-orphan-ambiguous");
        upsert_usage_event(&conn, &transcript("m1", "", 100, "claude-opus-5-5")).unwrap();
        upsert_usage_event(&conn, &transcript("m2", "", 101, "claude-opus-5-5")).unwrap();
        insert_request(&conn, &request("r1", 100, "claude-opus-5-5", 9.0)).unwrap();
        mark_backfilled(&conn);

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|e| e.cost_usd == 4.0), "{events:?}");
    }

    #[test]
    fn telemetry_for_a_session_with_no_transcript_rows_still_counts() {
        let conn = store("merge-no-transcript");
        upsert_usage_event(&conn, &transcript("m1", "r1", 100, "claude-opus-5-5")).unwrap();
        let mut gone = request("r9", 150, "claude-opus-5-5", 2.0);
        gone.session_id = "deleted-session".into();
        insert_request(&conn, &gone).unwrap();
        mark_backfilled(&conn);

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(events.len(), 2);
        assert_eq!(events[1].session_id, "deleted-session");
        assert_eq!(events[1].cost_usd, 2.0);
    }

    #[test]
    fn a_model_without_a_table_price_learns_its_rate_from_telemetry() {
        let conn = store("merge-learn");
        let model = "claude-newmodel-9";
        for i in 0..LEARN_MIN_REQUESTS {
            insert_request(&conn, &request(&format!("t{i}"), 10 + i, model, 3.0)).unwrap();
        }
        upsert_usage_event(&conn, &transcript("m1", "x1", 500, model)).unwrap();
        upsert_usage_event(&conn, &transcript("m2", "x2", 600, "claude-other-1")).unwrap();

        let events = load_usage_events(&conn).unwrap();

        // Each telemetry request had 1M input tokens for $3, so $3 per M.
        assert!((events[0].cost_usd - 3.0).abs() < 1e-9);
        assert_eq!(events[0].cost_source, CostSource::Learned);
        assert!(!events[0].unpriced);
        assert!(
            events[1].unpriced,
            "no telemetry for this model: still unpriced"
        );
        assert_eq!(events[1].cost_usd, 0.0);
    }

    #[test]
    fn too_few_telemetry_requests_teach_no_rate() {
        let conn = store("merge-learn-few");
        let model = "claude-newmodel-9";
        insert_request(&conn, &request("t0", 10, model, 3.0)).unwrap();
        upsert_usage_event(&conn, &transcript("m1", "x1", 500, model)).unwrap();

        let events = load_usage_events(&conn).unwrap();

        assert!(events[0].unpriced);
    }

    #[test]
    fn without_telemetry_rows_events_are_untouched() {
        let conn = store("merge-none");
        upsert_usage_event(&conn, &transcript("m1", "r1", 100, "claude-opus-5-5")).unwrap();

        let events = load_usage_events(&conn).unwrap();

        assert_eq!(events[0].cost_source, CostSource::Table);
        assert_eq!(events[0].cost_usd, 4.0);
    }
}
