# Rate limits file, version 1

A statusline writer leaves Claude Code's plan windows in `~/.config/ae/shared/claude-code-rate-limits.v1.json` so aetop can read them without a login token. aetop reads it after the login token and the `/usage` probe, so it is the last source tried.

```json
{
  "version": 1,
  "harness": "claude-code",
  "written_at": 1797001200,
  "five_hour": { "used_percentage": 23.5, "resets_at": 1797013800 },
  "seven_day": { "used_percentage": 41.0, "resets_at": 1797253200 }
}
```

- `version` must be `1`. A file of any other version is ignored.
- `written_at` is the UTC second the writer saved the file. aetop reads it as the time of the reading, so a file older than 15 minutes is never shown.
- `harness` must be `claude-code`. A file for any other harness is ignored.
- `five_hour` and `seven_day` are the windows of the `rate_limits` object Claude Code passes to the statusline on stdin, copied as they are. Each has `used_percentage` and `resets_at` (UTC seconds). A window may be missing.

A file that is missing, cannot be read or has another version gives no reading.

The fixture [claude-code-rate-limits.v1.json](../crates/aetop/tests/fixtures/limits/claude-code-rate-limits.v1.json) is the example the aetop tests read. The writer is any statusline script that produces this format.
