# Rate limits file, version 1

A statusline writer leaves Claude Code's plan windows in
`~/.config/ae/shared/claude-code-rate-limits.v1.json` so aetop can read them
without a login token. aetop reads it after the `/usage` probe.

```json
{
  "version": 1,
  "written_at": 1797001200,
  "rate_limits": {
    "five_hour": { "used_percentage": 23.5, "resets_at": 1797013800 },
    "seven_day": { "used_percentage": 41.0, "resets_at": 1797253200 }
  }
}
```

- `version` must be `1`. A file of any other version is ignored.
- `written_at` is the UTC second the writer saved the file. aetop reads it as
  the time of the reading, so a file older than 15 minutes is never shown.
- `rate_limits` is the object Claude Code passes to the statusline on stdin,
  copied as it is. Each window has `used_percentage` and `resets_at` (UTC
  seconds). A window may be missing.

A file that is missing, cannot be read or has another version gives no
reading.

The fixture `crates/aetop/tests/fixtures/limits/claude-code-rate-limits.v1.json`
is the example both the writer and aetop test against.
