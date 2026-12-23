<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# aetop

**See what your coding agents cost, and how close you are to your plan limits.** aetop is a terminal dashboard for Claude Code and Codex. It reads the session history already on your machine, prices it and draws it. Your data stays local unless you turn on sync.

![The aetop terminal view: a budget header above charts of spend, tokens and burn-up](docs/images/aetop-month.svg)

<sub>Every picture here uses sample data.</sub>

## Features

- **Cost and tokens** per day, model, repo, branch and session, compared with the previous day, week or month.
- **Plan limits** in the header, with the time each one runs out at the current pace and a burn-up chart.
- **Both harnesses** side by side. Tool, skill, agent and latency breakdowns appear when telemetry is on.
- **Your layout.** Press `e` to choose panels, `Tab` or `F1` to `F12` to switch tabs. aetop restores your last view.

## Quick start

There is no release yet. Build with the Rust version in `rust-toolchain.toml`:

```sh
cargo build --release
./target/release/aetop          # your history, no setup needed
./target/release/aetop setup    # adds live telemetry, session state and plan limits
```

[Set up](docs/setup.md) lists each change `aetop setup` makes to your files. `aetop uninstall` puts them back.

## Screens

| Numbers | Breakdown |
| --- | --- |
| <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/numbers-light.svg"><img alt="The Numbers tab" src="docs/images/aetop/numbers-dark.svg"></picture> | <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/breakdown-light.svg"><img alt="The Breakdown tab" src="docs/images/aetop/breakdown-dark.svg"></picture> |

## Install a release

These steps work once the first release is out.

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

Or download `aetop-<version>-<target>.tar.gz` for your platform from the latest release. There is no Windows build yet. Check the archive before you unpack it:

```sh
sha256sum -c --ignore-missing SHA256SUMS
gh attestation verify aetop-<version>-<target>.tar.gz --repo amplifiedengineer/aetop
tar -xzf aetop-<version>-<target>.tar.gz -C ~/.local/bin
```

## Commands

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

## Privacy

**Reads**, and changes only what [setup](docs/setup.md) lists:

- Claude Code session history in `~/.claude/projects`, or in `$CLAUDE_CONFIG_DIR/projects` when that variable is set.
- Codex rollouts in `~/.codex/sessions`.
- The plan and usage fields Claude Code caches in `~/.claude.json`. `aetop doctor` lists which fields exist and never prints an email, name, id, organization or token.
- The rate limits file a statusline writer leaves in `~/.config/ae/shared`. See [docs/rate-limits-file-v1.md](docs/rate-limits-file-v1.md).
- With your consent and on macOS only, the Claude Code login token (see [Plan limits](#plan-limits)).

The session history holds your prompts and replies. aetop reads the token counts, model, time, repo, branch and the names of the skills and agents used. It does not store prompt text, except that an agent call with no type is named by its short task description.

**Sends**:

By default aetop sends only these requests:

- A download of the public model price list from `raw.githubusercontent.com`. It carries no data about you. Set `usage.priceRefresh` to `off` to stop it. aetop then prices usage from the list built into the program.
- A call to `api.anthropic.com` to read your plan limits, only when you said yes to the login token question. The token goes to that host and nowhere else. Read [SECURITY.md](SECURITY.md) for the rules.
- The `claude` program run for the `/usage` probe, which makes its own calls to Anthropic as any Claude Code command does. It costs no tokens.

The telemetry receiver listens on 127.0.0.1 only. Claude Code and Codex send to it, and aetop forwards nothing. Sync sends data only when you turn it on (see [Sync](docs/sync.md)).

**Stores** everything in `~/.ae/aetop/`, a folder of mode `0700`:

- `usage.db`, the usage store (mode `0600`). Several processes can use it at once.
- `config.json`, the settings.
- `setup.json` and `backups/`, from `aetop setup`.
- The collector's port and token, in a file of mode `0600`. `aetop status` shows the port and never the token.

## Plan limits

The header budget names where each limit came from. For Claude Code aetop tries these sources in order and keeps the first fresh reading:

1. The login token, on macOS and only if you agreed in setup. aetop reads the token from the Keychain for each call, sends it to `api.anthropic.com` over TLS, and never stores or logs it.
2. The `/usage` probe, which runs `claude -p "/usage"` in an empty folder with hooks and telemetry off.
3. The shared rate limits file.

For Codex, aetop reads the `rate_limits` that Codex writes into its rollouts. The collector polls Claude Code every 5 minutes (`limits.claude.intervalMinutes`), and only while Claude Code is in use or the dashboard is open. The details and the exact commands are in [docs/harness-contract.md](docs/harness-contract.md).

When a plan has no 5 hour and weekly windows, the header says so and shows no zeros. aetop uses the monthly budget you set in `usage.budget.monthlyUsd` only when it detects no limit. Run `aetop doctor` to see which sources exist on a machine, and `aetop doctor --raw` for the six plan fields.

## Documentation

| Page | Covers |
| --- | --- |
| [Set up](docs/setup.md) | what setup changes, uninstall, the telemetry receiver |
| [Settings](docs/settings.md) | every `aetop config` key and its default |
| [Sync](docs/sync.md) | usage across machines, and what leaves yours |
| [Harness contract](docs/harness-contract.md) | the exact hooks and commands for each harness |
| [Releasing](docs/releasing.md) | how a release is cut |

## Develop

```sh
just check
```

That runs `cargo fmt`, `cargo clippy`, the tests and the docs link check. You can run the link check alone with `node scripts/check-docs.mjs`. See [docs/releasing.md](docs/releasing.md) for how a release is cut.

## Security

Report a vulnerability as [SECURITY.md](SECURITY.md) describes.

## License

Apache-2.0. See [LICENSE](LICENSE).
