<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# aetop

A token and cost dashboard for Claude Code and Codex. It reads the session history those tools already keep on your machine, prices it, and shows it in a terminal view or as a text or JSON report. Everything stays local unless you turn on sync.

## What it shows

- Cost and tokens per day, model, repo, branch and session, compared with the previous day, week or month.
- Cache read and write tokens, split into the five minute and one hour tiers.
- Tool, skill and agent breakdowns and latency, when telemetry is on.
- Tabs with the panels you choose. Press `e` to edit the layout, `Tab` and `F1` to `F12` to switch tabs.
- A budget in the header, with your plan limits and the time each one runs out at the current pace.
- Claude Code and Codex side by side, with the last tab, range, sort and filter restored on the next start.

## Install

The install steps below work once the first release is out.

Install with Homebrew on macOS or Linux:

```sh
brew install amplifiedengineer/tap/aetop
```

Homebrew 6.0.0 and later asks you to trust a tap that is not official. The full name above trusts only that formula.

Or use the install script. It checks the archive against `SHA256SUMS`, checks the build attestation when `gh` can, and runs `aetop --version`:

```sh
curl -fsSL https://raw.githubusercontent.com/amplifiedengineer/aetop/main/install.sh | bash
```

The script puts `aetop` in `~/.local/bin`. Set `AETOP_BIN_DIR` to use another folder and `AETOP_REF=v1.2.3` to pick a release. Set `AETOP_REQUIRE_ATTESTATION=1` to stop unless the attestation verifies. A release that has no attestation is refused either way. For a private repository, log in with `gh auth login` first. It supports macOS and Linux on arm64 and x86_64.

Or download `aetop-<version>-<target>.tar.gz` for your platform from the latest release. For Windows (x86_64) there is an archive only. Check it before you unpack it:

```sh
sha256sum -c --ignore-missing SHA256SUMS
gh attestation verify aetop-<version>-<target>.tar.gz --repo amplifiedengineer/aetop
tar -xzf aetop-<version>-<target>.tar.gz -C ~/.local/bin
```

Or build from source with the Rust version in `rust-toolchain.toml`:

```sh
cargo build --release
./target/release/aetop
```

## Set up

Run `aetop` once to see your history. It needs no setup to read transcripts. To add live telemetry, session state and plan limits, run:

```sh
aetop setup
```

Setup asks which harness to set up, then makes these changes:

- Claude Code: in `~/.claude/settings.json` it adds the telemetry `env` keys that point at aetop's local collector, and five hooks (`SessionStart`, `UserPromptSubmit`, `Stop`, `Notification` and `SessionEnd`) that run `aetop hook`.
- Codex: in `~/.codex/config.toml` it sets `notify` to `aetop hook turn`, and fills `[otel]` so Codex sends its logs to the collector. It turns the trace exporter off and keeps prompt logging off.

Setup asks before it replaces something that is not aetop's, such as a program Codex already runs at the end of a turn. For Claude Code it also asks whether aetop may read your login token to fetch plan limits (see Plan limits). Pass `--harness claude`, `--harness codex` or `--yes` to skip the questions. `--yes` takes the default answer: it replaces nothing and leaves the login token off.

Setup records every change in a manifest, `~/.ae/aetop/setup.json`. To undo setup, run:

```sh
aetop uninstall
```

It puts back each value setup changed, removes the files setup created, and deletes the manifest. Backups of the edited files stay in `~/.ae/aetop/backups/`. The manifest format is in [docs/setup-manifest-v1.md](docs/setup-manifest-v1.md).

## Use

```sh
aetop                  # terminal view, this month against last month
aetop --summary        # text summary and exit
aetop --json           # the same numbers as JSON
aetop --range 30d      # today, week, last-week, month, last-month, 30d, 60d, 90d, all
aetop --account NAME   # one account only, by key or name
aetop status           # is the telemetry receiver running
aetop collect          # run the local OpenTelemetry receiver in the foreground
aetop stop             # stop the running receiver
aetop prune --dry-run  # say what old telemetry rows would be removed
aetop doctor           # where plan limits can be read on this machine
aetop config list      # every setting with its value
aetop account list     # accounts in the store, with name, assign and undo commands
aetop machine          # this machine's id and name
aetop sync status      # sync is off until you enable it
```

Run `aetop --help` or `aetop <command> --help` for the options of each command.

Times and days use your local time zone by default, and a day runs from local midnight to local midnight. Every view says which zone it uses. To use UTC, pass `--utc`, set `AETOP_TZ=utc`, or run `aetop config set usage.timeZone utc`. The flag beats the environment variable, which beats the setting. Weeks start on Monday unless `usage.weekStart` says otherwise.

## What aetop reads

aetop only reads these files and never changes them, except where Set up says so:

- Claude Code session history in `~/.claude/projects`, or in `$CLAUDE_CONFIG_DIR/projects` when that variable is set.
- Codex rollouts in `~/.codex/sessions`.
- The plan and usage fields Claude Code caches in `~/.claude.json`. `aetop doctor` lists which fields exist and never prints an email, name, id, organization or token.
- The rate limits file a statusline writer leaves in `~/.config/ae/shared`. See [docs/rate-limits-file-v1.md](docs/rate-limits-file-v1.md).
- With your consent and on macOS only, the Claude Code login token (see Plan limits).

The session history holds your prompts and replies. aetop reads the token counts, model, time, repo and branch from it. It does not store prompt text.

## What aetop sends

By default aetop sends only these requests:

- A download of the public model price list from `raw.githubusercontent.com`. It carries no data about you. Set `usage.priceRefresh` to `off` to stop it. aetop then prices usage from the list built into the program.
- A call to `api.anthropic.com` to read your plan limits, only when you said yes to the login token question. The token goes to that host and nowhere else. Read [SECURITY.md](SECURITY.md) for the rules.
- The `claude` program run for the `/usage` probe, which makes its own calls to Anthropic as any Claude Code command does. It costs no tokens.

The telemetry receiver listens on 127.0.0.1 only. Claude Code and Codex send to it, and aetop forwards nothing. Sync sends data only when you turn it on (see Sync).

## Plan limits

The header budget names where each limit came from. For Claude Code aetop tries these sources in order and keeps the first fresh reading:

1. The login token, on macOS and only if you agreed in setup. aetop reads the token from the Keychain for each call, sends it to `api.anthropic.com` over TLS, and never stores or logs it.
2. The `/usage` probe, which runs `claude -p "/usage"` in an empty folder with hooks and telemetry off.
3. The shared rate limits file.

For Codex, aetop reads the `rate_limits` that Codex writes into its rollouts. The collector polls Claude Code every 5 minutes (`limits.claude.intervalMinutes`), and only while Claude Code is in use or the dashboard is open. The details and the exact commands are in [docs/harness-contract.md](docs/harness-contract.md).

When a plan has no 5 hour and weekly windows, the header says so and shows no zeros. aetop uses the monthly budget you set in `usage.budget.monthlyUsd` only when it detects no limit. Run `aetop doctor` to see which sources exist on a machine, and `aetop doctor --raw` for the six plan fields.

## Where it keeps its data

Everything lives in `~/.ae/aetop/`, in a folder of mode `0700`:

- `usage.db`, the usage store (mode `0600`). Several processes can use it at once.
- `config.json`, the settings.
- `setup.json` and `backups/`, from `aetop setup`.
- The collector's port and token, in a file of mode `0600`. `aetop status` shows the port and never the token.

## Settings

Read and change them with `aetop config get|set|list`, for example `aetop config set usage.theme dark`. An invalid value is ignored with a warning. A missing one means the default.

| Key | Default | Values |
| --- | --- | --- |
| `usage.theme` | `default` | `default`, `spectrum`, `dark`, `light`, `mono` |
| `usage.maskAccount` | `false` | true or false |
| `usage.weekStart` | `monday` | `monday`, `sunday`, `saturday` |
| `usage.timeZone` | `local` | `local`, `utc` |
| `usage.telemetry` | `auto` | `auto`, `off` |
| `usage.priceRefresh` | `auto` | `auto`, `off` |
| `usage.budget.monthlyUsd` | `0` | number |
| `usage.budget.weeklyUsd` | `0` | number |
| `usage.ui.layout` | empty | text like `Charts=spend.daily,burnup\|tokens;Numbers=models,sessions`. Press `e` to edit it in the view |
| `usage.ui.state` | empty | text aetop writes to restore the screen setup |
| `collector.idleMinutes` | `30` | minutes of silence before the collector stops, 0 for never |
| `limits.claude.command` | empty | path of the `claude` program for the probe, empty to search `PATH` |
| `limits.claude.intervalMinutes` | `5` | minutes between two limit reads |
| `limits.claude.tokenFetch` | `false` | true or false |

`limits.claude.tokenFetch` lets aetop read the Claude Code login token. `aetop setup` asks for it, and `aetop setup --yes` leaves it off. Run `aetop config set limits.claude.tokenFetch false` to turn it off. `aetop uninstall` turns it off too.

## Telemetry receiver

`aetop collect` listens on 127.0.0.1 only and stores API request cost and token rows, tool call timings and API errors from the JSON telemetry. It does not store prompts, tool content, paths, emails or user ids. The receiver checks a bearer token. Its default port is 47328, chosen once and then kept.

After `aetop setup`, aetop commands and hooks start the collector when none runs. It stops by itself after 30 minutes with no heartbeat or telemetry request. Without the receiver, every total still comes from the session transcripts. Where telemetry covers a request, it replaces the transcript values for that request only.

## Sync

Sync copies usage between your machines through a database you own. It is off until you run `aetop sync enable --remote <url> --account <key>`. Until then nothing talks to the network.

When on, `aetop sync push` sends only these columns of each usage row: event id, time, model, effort, the harness id (for example `codex`), the token counts and the cost. The account and the repo leave as salted hashes. Session ids, branches, paths and emails never leave. Rows pushed before the harness id was sent carry no harness, and a machine that already pulled such a row keeps it without one, because a pull only updates the growing columns. The database token comes from the `AETOP_SYNC_TOKEN` environment variable, and aetop does not store it. `aetop sync disable` turns it off and keeps local data, and `aetop sync purge` also removes this machine's rows from the remote. Run `aetop sync --help` for all options. Synced cost is the transcript estimate, and requests only telemetry saw stay on the machine that saw them.

## Develop

```sh
just check
```

That runs `cargo fmt`, `cargo clippy`, the tests and the docs link check. You can run the link check alone with `node scripts/check-docs.mjs`. See [docs/releasing.md](docs/releasing.md) for how a release is cut.

## Security

Report a vulnerability as [SECURITY.md](SECURITY.md) describes.

## License

Apache-2.0. See [LICENSE](LICENSE).
