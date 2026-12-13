# aetop

`aetop` is a token and cost dashboard for Claude Code and Codex sessions.

```sh
cargo build --release
./target/release/aetop
```

It reads the session history those tools already keep on your machine, prices it, and shows it in a terminal view or as a text or JSON report. Everything stays local.

## What it shows

- Cost and tokens per day, model, repo, branch and session, with a comparison against the previous day, week or month.
- Cache read and write tokens, split into the five minute and one hour tiers.
- Tool, skill and agent breakdowns and latency, when Claude Code telemetry is on (see the receiver below).
- Tabs (Charts, Numbers, Breakdown by default) with the panels you choose. Press `e` to edit the layout, `Tab` and `F1` to `F12` to switch tabs. The header, with the budget in it, stays on every tab.
- The budget, in the header, with the rate limits and, beside each limit, when it is reached at the current pace, and an Hourly chart of the cost of the last 24 hours. The limits come from the shared limits file a statusline writes (Pro and Max windows), from the usage numbers Claude Code caches in its config file (the 5 hour and weekly windows, or the monthly spend limit on Enterprise, shown with its age), or from a budget you set.
- Your last tab, range, views, sorts and filter, restored on the next start.
- Codex session history, read the same way.

## Install

Build from source with the Rust version in `rust-toolchain.toml`:

```sh
cargo build --release
./target/release/aetop
```

## Use

```sh
aetop                 # terminal view, this month against last month
aetop --summary       # text summary and exit
aetop --json          # the same numbers as JSON
aetop --range 30d     # today, week, last-week, month, last-month, 30d, 60d, 90d, all
aetop status          # is the telemetry receiver running
aetop collect         # run the local OpenTelemetry receiver in the foreground
aetop prune --dry-run # say what old telemetry rows would be removed
aetop doctor          # where the limits can be read on this machine (add --raw for the plan field values)
```

Times and days use your local time zone by default, daylight saving included, and a day runs from local midnight to local midnight. Every view says which zone it uses: the footer of the terminal view reads `local time (UTC+10)` or `UTC`, the text summary opens with `Times and days are in ...`, and `--json` carries a `time_zone` object with the `mode`, the `offset_seconds` and a `label`. To use UTC instead, pass `--utc` (or `--local` to force the default), set `AETOP_TZ=utc`, or run `aetop config set usage.timeZone utc`. The flag beats the environment variable, which beats the setting. A value that is not `local` or `utc` is ignored with a warning. Weeks start on Monday unless `usage.weekStart` says otherwise.

It finds Claude Code history in `~/.claude/projects`, or in `$CLAUDE_CONFIG_DIR/projects` when that variable is set.

## Limits on Enterprise and other plans

The budget in the header names where each limit came from: `measured` (the statusline, `measured, stale` when the reading is over six hours old), `cached` (the Claude Code config file, with its age; over six hours old it reads `cached ... ago, plus this machine since`: the amount Claude Code read stays as the floor and this machine's messages after the read are added, so other machines and the web apps since the read are missed; with no amount in the cache it reads `limit cached ... ago, used is this machine only`), `manual, local` (`manual, all machines` once synced rows exist) (the `usage.budget.*` keys, counted from this machine's transcripts, so it covers this machine and the local month, and never matches a percentage the Claude usage page shows for an organization limit). When the bar is a manual budget or a stale cache, a line under it says what Claude Code last reported as used this month and how old that is; `/usage` in Claude Code refreshes it. Whether that figure covers the whole organization is not documented, so it is never called the organization total. A detected monthly limit (statusline, or cache however old) wins over `usage.budget.monthlyUsd`, which is used only when nothing is detected. The cached numbers are not documented by Anthropic and can change. When a plan has no 5 hour and weekly windows, the header says so and does not show zeros. The plan comes from the rate limit tier names (Max) and the organization fields (Enterprise). Anything else shows as "Unknown plan".

Run `aetop doctor` to see which sources exist on a machine. It lists field names, ages, the plan label, the window percentages and the manual budget amounts, and never an email, name, id, organization or token. `aetop doctor --raw` adds the values of six plan fields and the cached spend limit.

## Where it keeps its data

aetop keeps its database in `~/.config/ae/aetop/usage.db` (folder `0700`, file `0600`). It is created on first use, so every command works on a new machine. Lock and receiver files sit next to it. Several processes can use it at once (the terminal view and the receiver); it runs in WAL mode with a busy timeout.

Settings live in `~/.config/ae/aetop/config.json`, a nested JSON object with a `usage` key. Read and change them with `aetop config`. An invalid value is ignored with a warning, and a missing one means the default.

| Key | Default | Values |
| --- | --- | --- |
| `usage.theme` | `default` | `default`, `spectrum`, `dark`, `light`, `mono` |
| `usage.maskAccount` | `false` | true or false |
| `usage.weekStart` | `monday` | `monday`, `sunday`, `saturday` |
| `usage.timeZone` | `local` | `local`, `utc` |
| `usage.telemetry` | `auto` | `auto`, `off` |
| `usage.budget.monthlyUsd` | `0` | number |
| `usage.budget.weeklyUsd` | `0` | number |
| `usage.ui.layout` | empty | text like `Charts=spend.daily,burnup\|tokens,spend.total\|spend.model,hourly;Numbers=models,live,sessions;Breakdown=breakdown.skills\|breakdown.agents,breakdown.tools\|breakdown.health,breakdown.projects`; press `e` in aetop to edit, changes save at once |
| `usage.ui.state` | empty | text written by aetop: the screen setup it restores |

## Telemetry receiver

`aetop collect` listens on 127.0.0.1 only and stores API request cost and token rows, tool call timings and API errors from Claude Code's JSON telemetry. Prompts, tool content, paths, emails and user ids are never stored. The receiver checks a bearer token. Its port and token are in `collector.json` in the data folder (owner-only; `aetop status` shows the port and never prints the token). To point a Claude Code session at it, set `CLAUDE_CODE_ENABLE_TELEMETRY=1`, `OTEL_LOGS_EXPORTER=otlp`, `OTEL_METRICS_EXPORTER=otlp`, `OTEL_EXPORTER_OTLP_PROTOCOL=http/json`, `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:<port>` and `OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer <token>"` for that session. Without the receiver, every total still comes from the session transcripts.

## Use it as a library

The crate `aetop` exposes the same code the binary runs. `entry::run` picks the time zone itself when `tz::init` has not run, so a caller gets the same local-time default and the same `usage.timeZone` setting. The API is still settling, so expect changes between minor versions until 1.0.

## Develop

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --workspace --lib --bins -- -D warnings -D clippy::unwrap_used -D clippy::expect_used
cargo test --workspace
```

## License

Apache-2.0. See [LICENSE](../../LICENSE).
