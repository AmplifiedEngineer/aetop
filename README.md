<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# AE Agent Budget Dashboard

**See what your coding agents cost, and how close you are to your Claude Code plan limits.** AE Agent Budget Dashboard is a terminal dashboard for Claude Code and Codex. Its command is `aetop`. It reads the session history already on your machine, prices it and draws it. Your data stays local unless you turn on sync.

![The AE Agent Budget Dashboard terminal view: the spend and the plan limits above charts of burn-up, models, spend per hour, spend per day and tokens per day](docs/images/aetop-month.svg)

<sub>Every picture here uses sample data.</sub>

## Features

- **Claude Code plan limits** at the top of every tab, with where your current pace ends. Press `i` for every figure.
- **Cost and tokens** per day, hour, model, repo and session, compared with the period before.
- **Every session**, live or past, with its cost, tokens, models, agents and skills. Press `Enter` to read what was said, also after the transcript is gone.
- **Agents, skills and tools:** what each one costs, how often it fails and how long it takes.
- **Your layout.** Press `e` to arrange the panels on the dashboard itself, with the keys or the mouse.
- **Claude Code and Codex** together, for one account or all of them, on one machine or many.

The [feature tour](docs/features.md) shows each one with a picture.

## Quick start

Install a [release](#install-a-release), then run:

```sh
aetop          # your history, no setup needed
aetop setup    # adds live telemetry, session state and plan limits
```

To build from source, use the Rust version in `rust-toolchain.toml`: `cargo build --release`, then run `./target/release/aetop`.

In a terminal, `aetop setup` is a short wizard. It also installs a background service that keeps collecting while aetop is closed, unless you say no. To preview the changes, run `aetop setup --dry-run`. To put everything back, run `aetop uninstall`. [Set up](docs/setup.md) lists each change and the options for scripts.

## Screens

| Every session, live or past | Read what was said |
| --- | --- |
| <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/sessions-light.svg"><img alt="The Sessions tab" src="docs/images/aetop/sessions-dark.svg"></picture> | <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/conversation-light.svg"><img alt="A conversation in a window over the dashboard" src="docs/images/aetop/conversation-dark.svg"></picture> |

| Agents, skills, tools and health | Edit the layout in place |
| --- | --- |
| <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/breakdown-light.svg"><img alt="The Breakdown tab" src="docs/images/aetop/breakdown-dark.svg"></picture> | <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/add-panel-light.svg"><img alt="The layout editor adding a panel" src="docs/images/aetop/add-panel-dark.svg"></picture> |

| Every limit and its figures | How fast you spend |
| --- | --- |
| <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/details-light.svg"><img alt="The details window" src="docs/images/aetop/details-dark.svg"></picture> | <picture><source media="(prefers-color-scheme: light)" srcset="docs/images/aetop/charts-light.svg"><img alt="The Charts tab" src="docs/images/aetop/charts-dark.svg"></picture> |

More in the [feature tour](docs/features.md).

## Install a release

Install with Homebrew on Apple Silicon macOS or Linux:

```sh
brew install amplifiedengineer/tap/aetop
```

Homebrew 6.0.0 and later asks you to trust a tap that is not official. The full name above trusts only that formula.

Or install with Nix on Apple Silicon macOS or Linux:

```sh
nix profile install github:amplifiedengineer/nix#aetop
```

Install it before you run `aetop setup`. The hooks need `aetop` on PATH, and `nix run` does not put it there.

Or use the install script. It checks the archive against `SHA256SUMS`, checks the build attestation when `gh` can, and runs `aetop --version`:

```sh
curl -fsSL https://raw.githubusercontent.com/amplifiedengineer/aetop/main/install.sh | bash
```

The script puts `aetop` in `~/.local/bin`. Set `AETOP_BIN_DIR` to use another folder and `AETOP_REF=v1.2.3` to pick a release. Set `AETOP_REQUIRE_ATTESTATION=1` to stop unless the attestation verifies. A release that has no attestation is refused either way. It supports macOS on Apple Silicon and Intel, and Linux on arm64 and x86_64.

On Windows, download `aetop-<version>-x86_64-pc-windows-msvc.zip`, or `aetop-<version>-aarch64-pc-windows-msvc.zip` on Arm, from the latest release, put `aetop.exe` in a folder on your PATH, and run `aetop setup` in a terminal. Setup edits `%USERPROFILE%\.claude` and `%USERPROFILE%\.codex` the same way it edits `~/.claude` and `~/.codex`.

Or download `aetop-<version>-<target>.tar.gz` for your platform from the latest release. Check the archive before you unpack it:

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
aetop sync status      # sync is off until you enable it, see docs/sync.md
```

Run `aetop --help` or `aetop <command> --help` for the options of each command.

Times and days use your local time zone by default, and a day runs from local midnight to local midnight. Every view says which zone it uses. To use UTC, pass `--utc`, set `AETOP_TZ=utc`, or run `aetop config set usage.timeZone utc`. The flag beats the environment variable, which beats the setting. Weeks start on Monday unless `usage.weekStart` says otherwise.

## Privacy

**Reads**, and changes only what [setup](docs/setup.md) lists:

- Claude Code session history in `~/.claude/projects`, or in `$CLAUDE_CONFIG_DIR/projects` when that variable is set.
- Codex rollouts in `~/.codex/sessions`.
- The plan and usage fields Claude Code caches in `~/.claude.json`. `aetop doctor` lists which fields exist and never prints an email, name, id, organization or token.
- The rate limits file a statusline writer leaves in `~/.config/ae/shared`. See [docs/rate-limits-file-v1.md](docs/rate-limits-file-v1.md).

The session history holds your prompts and replies. aetop reads the token counts, model, time, repo, branch and the names of the skills and agents used. It also keeps a copy of your prompts, the replies and one line for each tool call for 30 days, so you can read a session after its transcript is gone. The copy stays on this machine, and sync does not send it. Set `history.days` to `0` to keep no copy and delete the one it has.

**Sends**:

By default aetop sends only these requests:

- A download of the public model price list from `raw.githubusercontent.com`. It carries no data about you. Set `usage.priceRefresh` to `off` to stop it. aetop then prices usage from the list built into the program.
- The `claude` program run for the `/usage` probe, which makes its own calls to Anthropic as any Claude Code command does. It costs no tokens.
- The figures and up to 24 shortened prompts of each active session, about once an hour, to OpenAI through your `codex` program, or to Anthropic through `claude` when there is no `codex` or it cannot answer. This covers the sessions of both agents. A small model turns them into [insights](docs/dashboard.md#insights). **To turn this off, run `aetop config set insights.enabled false`.**

The telemetry receiver listens on 127.0.0.1 only. Claude Code and Codex send to it, and aetop forwards nothing. Sync sends data only when you turn it on (see [Sync](docs/sync.md)).

**Stores** everything in `~/.ae/aetop/`, a folder of mode `0700`:

- `usage.db`, the usage store (mode `0600`). Several processes can use it at once.
- `history.db`, the copy of your conversations and the insights (mode `0600`), at most `history.days` days old.
- `config.json`, the settings.
- `setup.json` and `backups/`, from `aetop setup`. `backups/` also holds up to 5 full copies of the usage store, made before a reset. Delete them to remove that history.
- The collector's port and token, in a file of mode `0600`. `aetop status` shows the port and never the token.

## Plan limits

The details window (`i`) names where each limit came from. For Claude Code aetop tries these sources in order and keeps the first fresh reading:

1. The `/usage` probe, which runs `claude -p "/usage"` in an empty folder with hooks and telemetry off.
2. The shared rate limits file.

aetop does not read your Claude login token from the Keychain. Only `aetop account fingerprint` reads `CLAUDE_CODE_OAUTH_TOKEN`, to print a short one-way hash of it.

For Codex, aetop reads the `rate_limits` that Codex writes into its rollouts. The collector polls Claude Code every 5 minutes (`limits.claude.intervalMinutes`), and only while Claude Code is in use or the dashboard is open. The details and the exact commands are in [docs/harness-contract.md](docs/harness-contract.md).

When a plan has no 5 hour and weekly windows, the details window says so and shows no zeros. aetop uses the monthly budget you set in `usage.budget.monthlyUsd` only when it detects no limit. Run `aetop doctor` to see which sources exist on a machine, and `aetop doctor --raw` for the six plan fields.

## Documentation

| Page | Covers |
| --- | --- |
| [Feature tour](docs/features.md) | what the dashboard does, with pictures |
| [Use the dashboard](docs/dashboard.md) | the screen, the keys, the layout editor and the marks |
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
