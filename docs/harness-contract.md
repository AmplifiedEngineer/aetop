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
