# Harness contract

What aetop relies on in each coding agent, and how it behaves when that changes. A harness is one coding agent. Claude Code and Codex are the two aetop supports today.

## What a harness gives aetop

Each harness supplies up to five things:

1. A transcript source, the session history the agent keeps on disk. It is read only. Transcripts are always the base of every total.
2. An optional telemetry decoder. It turns the agent's OpenTelemetry logs into request rows, with a join key that says how a telemetry row matches a transcript request.
3. Limits sources, tried in order.
4. Setup and uninstall, which record every change in the manifest (see [setup-manifest-v1.md](setup-manifest-v1.md)).
5. Hooks that tell the collector the agent is in use.

Where telemetry covers a request, it replaces the transcript values for that request only. A request telemetry does not cover keeps its transcript values.

## Claude Code

### Transcripts

aetop reads `~/.claude/projects/**/*.jsonl`, or `$CLAUDE_CONFIG_DIR/projects` when that variable is set. It reads the model, time, token counts, repo and branch, and never stores message text.

### Hooks

`aetop setup` adds five hooks to `~/.claude/settings.json`:

| Claude Code event | Command | State it leaves |
| --- | --- | --- |
| `SessionStart` | `aetop hook start` | waiting |
| `UserPromptSubmit` | `aetop hook prompt` | working |
| `Stop`, at the end of a turn | `aetop hook stop` | waiting |
| `Notification` | `aetop hook waiting` | waiting |
| `SessionEnd` | `aetop hook end` | stopped |

A `SessionStart` that comes from a compaction leaves the state as it is, because a compaction can happen during a turn. `aetop hook end` does not start a collector. A hook reads Claude Code's JSON on stdin, starts the collector when none runs, posts a heartbeat to `POST /v1/heartbeat` with the bearer token, and records the session state. It always exits 0 and prints nothing, so a failure never blocks Claude Code. A hook run with `AETOP_PROBE=1` set does nothing.

No hook fires during a turn, so a long turn sends no heartbeat. Claude Code counts as in use when one of these holds:

- A Claude Code heartbeat or telemetry batch arrived in the last 10 minutes.
- A Claude Code session is not `stopped` and was updated in the last 6 hours.

### Telemetry

`aetop setup` writes these keys under `env` in `~/.claude/settings.json` (or `settings.json` in `$CLAUDE_CONFIG_DIR` when set): `CLAUDE_CODE_ENABLE_TELEMETRY=1`, `OTEL_LOGS_EXPORTER=otlp`, `OTEL_METRICS_EXPORTER=otlp`, `OTEL_TRACES_EXPORTER=none`, `OTEL_EXPORTER_OTLP_PROTOCOL=http/json`, `OTEL_EXPORTER_OTLP_ENDPOINT` (the collector's local URL), `OTEL_EXPORTER_OTLP_HEADERS` (the bearer header), `OTEL_METRICS_INCLUDE_ACCOUNT_UUID=false` and `OTEL_LOG_TOOL_DETAILS=1`. The header is written as `authorization=Bearer <token>`, in lowercase, which Claude Code sends as a header named `authorization`. The collector keeps its port and token across restarts, because these settings name them.

When an OTLP endpoint or header key, general or per signal (logs or metrics), is set to something aetop did not write, setup asks before it replaces it. On a yes it also points each per-signal key that is present at aetop. The default answer keeps it, and so does `--yes`. Setup then writes none of these keys, and aetop shows Claude Code usage from its transcripts only.

The join key is `SessionRequest`: a telemetry request and a transcript request match on the session and the request.

## Claude Code plan limits

aetop tries these sources in order and stores the first fresh reading. A reading older than 15 minutes is never shown.

1. The login token, on macOS and only when `limits.claude.tokenFetch` is `true`.
2. The `/usage` probe.
3. The shared rate limits file (see [rate-limits-file-v1.md](rate-limits-file-v1.md)).

The collector polls every `limits.claude.intervalMinutes` (5 by default), and only while Claude Code is in use or the dashboard is open.

### The login token

aetop reads the Claude Code login token from the macOS Keychain item with service `Claude Code-credentials`, and the macOS user name as the account. It calls `GET https://api.anthropic.com/api/oauth/usage` with the `Authorization` header and `anthropic-beta: oauth-2025-04-20`, and reads `five_hour` and `seven_day`. Anthropic does not document this endpoint, so it can change.

- The token is read before every call and dropped after it. It is never refreshed, logged, stored, cached or synced.
- An expired token, a missing item, a reply that is not 200 or a platform other than macOS gives no reading, and the probe runs next.
- The call uses its own HTTP agent with redirects off and checks the host before it adds the header.

[SECURITY.md](../SECURITY.md) lists the same rules as a policy.

### The `/usage` probe

The collector runs `claude -p "/usage" --output-format json --no-session-persistence` and reads the `Current session` and `Current week (all models)` lines of its `result`. The `claude` program comes from the `limits.claude.command` setting, else from the search path. A run that takes longer than 30 seconds is killed. A line that does not parse gives no reading.

The run is isolated as far as Claude Code allows:

- It runs in an empty folder under aetop's data folder, so no project's settings or hooks load.
- It sets `AETOP_PROBE=1`, which `aetop hook` reads to skip itself.
- It passes `--settings '{"disableAllHooks":true,"env":{"CLAUDE_CODE_ENABLE_TELEMETRY":"0"}}'`. Checked on Claude Code 2.1.296: user level hooks (a `SessionStart` hook for example) do run during `/usage`, `disableAllHooks` stops them and `/usage` still prints both limit lines. With telemetry pointed at a capture server the run sent no OTLP request, and turning telemetry off keeps a later release from counting the probe as Claude Code activity.
- `--bare` is not used. It skips hooks but also the login that `/usage` needs.

If a later Claude Code drops the `disableAllHooks` setting, the probe still runs and hooks may run with it.

## Codex

### Transcripts

aetop reads the rollouts in `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`, read only.

### Hooks

`aetop setup` sets `notify` in `~/.codex/config.toml` to `["aetop", "hook", "turn"]`. Codex runs one notify program only, so setup asks before it replaces another one and `--yes` leaves it alone. Codex passes its notify JSON as the last argument.

### Plan limits

aetop reads the `rate_limits` of the newest `token_count` event in the rollouts. The `primary` and `secondary` windows are the 5 hour and weekly windows. These readings are stored, and the budget view does not show them yet.

## Codex telemetry

Recorded on Codex 0.173.0 from one `codex exec` run: one prompt, one shell tool call and two model replies, with `log_user_prompt = false`. The scrubbed captures are in `crates/aetop/tests/fixtures/codex-otlp/default`. Each capture is a `.body` file (the request body as Codex sent it) and a `.request.json` file (method, path, content type and headers, with no credential).

### Protocol

- Content type: `application/json`
- Protobuf in the receiver: not needed, JSON covers every signal.
- Codex requires a `protocol` in every `otlp-http` exporter and has no default (without it Codex stops with `missing field protocol in otel.exporter`). aetop writes `protocol = "json"` because the receiver reads only JSON. The `binary` protocol was not captured.
- Codex posts to the full URL it is given, one per signal: `/v1/logs`, `/v1/traces` and `/v1/metrics`. A body is plain JSON, with no `Content-Encoding`.
- A trace body was about 1.2 MB, above the receiver's 1 MiB limit, and holds no token counts. aetop turns the trace exporter off.

### Where the token counts are

- Logs: one `codex.sse_event` record per model reply, with `event.kind` set to `response.completed`. This is the only per request source, and the one aetop reads.
- Metrics: `codex.turn.token_usage`, a histogram with one point per `token_type` (`input`, `cached_input`, `cache_write_input`, `output`, `reasoning_output`, `total`). It is sent once at exit, sums the whole run and has no session id, so it cannot be joined to a session. aetop ignores it.
- Traces: none.
- `codex.guardian_probe_comparison` logs repeat `input_token_count` and `output_token_count` for a tool call. They are not usage and are ignored.

### Log events

`codex.api_request`, `codex.conversation_starts`, `codex.startup_phase`, `codex.websocket_connect`, `codex.websocket_request`, `codex.sse_event`, `codex.user_prompt`, `codex.turn_ttft`, `codex.guardian_probe_comparison`, `codex.tool_decision` and `codex.tool_result`. A debug record with no `event.name` and the body `flushing OTEL metrics` closes the run.

`codex.sse_event` with `event.kind` of `response.completed` carries these attributes. Counts arrive as strings or as integers, whichever the event used, so a reader accepts both.

| Attribute | Meaning |
|---|---|
| `conversation.id` | The session id (see the join key below) |
| `event.timestamp` | RFC 3339 UTC time with milliseconds; `timeUnixNano` is 0 on every record |
| `model` | The model name, for example `gpt-6-luna` |
| `model_reasoning_effort` | The effort, absent on the startup request |
| `input_token_count` | Input tokens, cached ones included |
| `cached_token_count` | The cached part of the input |
| `output_token_count` | Output tokens, reasoning ones included |
| `reasoning_token_count` | The reasoning part of the output |
| `cache_write_token_count` | Cache writes, 0 in the capture |
| `tool_token_count` | The total of input and output |

The counts equal the rollout's `last_token_usage` for the same reply (input 20194, output 33 and then input 20250, cached 19968, output 5). The run also holds a first `response.completed` of 2 input tokens, which is Codex's startup request. The rollout has no line for it.

### Join key

`conversation.id` on every `codex.*` record equals the rollout session id (the `id` in `session_meta` and in the rollout file name). No attribute of `codex.sse_event` equals the turn id: `turn_id` appears only on `codex.guardian_probe_comparison` and in traces. No attribute names the request. So telemetry rows share a session id with the transcript but no request id, and Codex uses `JoinKey::None`: a session takes telemetry only when every one of its turns has a request of the same model and token counts.

- Session id in the fixtures, scrubbed: `uuid-1______________________________`

### Fixtures

The scrub keeps one value as one placeholder in every file. Trace bodies are not committed (their `.request.json` files are), and the metrics body keeps only `codex.turn.token_usage`. The counts below are the `response.completed` events in each body.

| Fixture | Signal | Events |
|---|---|---|
| `0001-v1-logs.body` | logs | 0 |
| `0003-v1-logs.body` | logs | 0 |
| `0004-v1-logs.body` | logs | 1 |
| `0006-v1-logs.body` | logs | 0 |
| `0007-v1-logs.body` | logs | 0 |
| `0008-v1-logs.body` | logs | 1 |
| `0009-v1-logs.body` | logs | 1 |
| `0011-v1-metrics.body` | metrics | 0 |
| `0012-v1-logs.body` | logs | 0 |

### How the rows are stored

The collector hands every logs body to each harness's decoder, and a body with nothing that harness sends gives no rows. A Codex reply becomes a telemetry request with `agent` set to `codex`, its timestamp as the request id, the cached tokens split out of the input as Codex's transcripts do, and a cost from aetop's price table, since Codex sends none. The `agent` column keeps each harness's rows apart when the merge runs per harness.

### What aetop writes

`aetop setup` sets `otel.exporter` to `otlp-http` with the collector's logs URL, `protocol = "json"` and the bearer header, `otel.trace_exporter` to `"none"`, and `otel.log_user_prompt` to `false`. It leaves `metrics_exporter` alone. Each key is recorded in the setup manifest, so `aetop uninstall` puts back what the file held.
