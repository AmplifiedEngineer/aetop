# Harness contract

What aetop relies on in each coding agent, and how it behaves when that
changes.

## Claude Code plan limits

aetop tries these sources in order and stores the first fresh reading.

1. The `/usage` probe.
2. The shared rate limits file, then the older `rate_limits.json`
   (see `rate-limits-file-v1.md`).

### The `/usage` probe

The collector runs `claude -p "/usage" --output-format json
--no-session-persistence` and reads the `Current session` and `Current week
(all models)` lines of its `result`. The `claude` program comes from the
`limits.claude.command` setting, else from the search path. A run that takes
longer than 30 seconds is killed. A line that does not parse gives no reading.

The run is isolated as far as Claude Code allows:

- It runs in an empty folder under aetop's data folder, so no project's
  settings or hooks load.
- It sets `AETOP_PROBE=1`, which `aetop hook` reads to skip itself.
- It passes `--settings '{"disableAllHooks":true,"env":{"CLAUDE_CODE_ENABLE_TELEMETRY":"0"}}'`.
  Checked on Claude Code 2.1.296: user level hooks (a `SessionStart` hook for
  example) do run during `/usage`, `disableAllHooks` stops them and `/usage`
  still prints both limit lines. With telemetry pointed at a capture server the
  run sent no OTLP request, and turning telemetry off keeps a later release
  from counting the probe as Claude Code activity.
- `--bare` is not used. It skips hooks but also the login that `/usage` needs.

If a later Claude Code drops the `disableAllHooks` setting, the probe still
runs and hooks may run with it.

## Codex telemetry

Recorded on Codex 0.173.0 from one `codex exec` run: one prompt, one shell
tool call and two model replies, with `log_user_prompt = false`. The scrubbed
captures are in `crates/aetop/tests/fixtures/codex-otlp/default`. Each capture
is a `.body` file (the request body as Codex sent it) and a `.request.json`
file (method, path, content type and headers, with no credential).

### Protocol

- Content type: `application/json`
- Protobuf in the receiver: not needed, JSON covers every signal.
- Codex requires a `protocol` in every `otlp-http` exporter and has no default
  (without it Codex stops with `missing field protocol in otel.exporter`).
  aetop writes `protocol = "json"` because the receiver reads only JSON. The
  `binary` protocol was not captured.
- Codex posts to the full URL it is given, one per signal: `/v1/logs`,
  `/v1/traces` and `/v1/metrics`. A body is plain JSON, with no
  `Content-Encoding`.
- A trace body was about 1.2 MB, above the receiver's 1 MiB limit, and holds
  no token counts. aetop turns the trace exporter off.

### Where the token counts are

- Logs: one `codex.sse_event` record per model reply, with `event.kind` set to
  `response.completed`. This is the only per request source, and the one aetop
  reads.
- Metrics: `codex.turn.token_usage`, a histogram with one point per
  `token_type` (`input`, `cached_input`, `cache_write_input`, `output`,
  `reasoning_output`, `total`). It is sent once at exit, sums the whole run
  and has no session id, so it cannot be joined to a session. aetop ignores
  it.
- Traces: none.
- `codex.guardian_probe_comparison` logs repeat `input_token_count` and
  `output_token_count` for a tool call. They are not usage and are ignored.

### Log events

`codex.api_request`, `codex.conversation_starts`, `codex.startup_phase`,
`codex.websocket_connect`, `codex.websocket_request`, `codex.sse_event`,
`codex.user_prompt`, `codex.turn_ttft`, `codex.guardian_probe_comparison`,
`codex.tool_decision` and `codex.tool_result`. A debug record with no
`event.name` and the body `flushing OTEL metrics` closes the run.

`codex.sse_event` with `event.kind` of `response.completed` carries these
attributes. Counts arrive as strings or as integers, whichever the event used,
so a reader accepts both.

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

The counts equal the rollout's `last_token_usage` for the same reply (input
20194, output 33 and then input 20250, cached 19968, output 5). The run also
holds a first `response.completed` of 2 input tokens, which is Codex's startup
request. The rollout has no line for it.

### Join key

`conversation.id` on every `codex.*` record equals the rollout session id
(the `id` in `session_meta` and in the rollout file name). No attribute of
`codex.sse_event` equals the turn id: `turn_id` appears only on
`codex.guardian_probe_comparison` and in traces. No attribute names the
request. So telemetry rows share a session id with the transcript but no
request id, and Codex uses `JoinKey::None`: a session takes telemetry only
when every one of its turns has a request of the same model and token counts.

- Session id in the fixtures, scrubbed: `uuid-1______________________________`

### Fixtures

The scrub keeps one value as one placeholder in every file. Trace bodies are
not committed (their `.request.json` files are), and the metrics body keeps
only `codex.turn.token_usage`. The counts below are the `response.completed`
events in each body.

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

The collector hands every logs body to each harness's decoder, and a body with
nothing that harness sends gives no rows. A Codex reply becomes a telemetry
request with `agent` set to `codex`, its timestamp as the request id, the
cached tokens split out of the input as Codex's transcripts do, and a cost from
aetop's price table, since Codex sends none. The `agent` column keeps each
harness's rows apart when the merge and the reconcile run per harness.

### What aetop writes

`aetop setup` sets `otel.exporter` to `otlp-http` with the collector's logs
URL, `protocol = "json"` and the bearer header, `otel.trace_exporter` to
`"none"`, and `otel.log_user_prompt` to `false`. It leaves `metrics_exporter`
alone. Each key is recorded in the setup manifest, so `aetop uninstall` puts
back what the file held.
