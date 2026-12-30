<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Set up AE Agent Budget Dashboard

Run `aetop` once to see your history. It needs no setup to read transcripts. To add live telemetry, session state and plan limits, run:

```sh
aetop setup
```

In a terminal, setup is a wizard: choose the parts, confirm the files it changes, watch it apply, then read the result. It asks one more question when a harness already sends telemetry somewhere else. The Sync part is off until you choose it. Without a terminal, or with `--yes`, `--harness` or `--daemon`, setup asks plain questions or none. It makes these changes:

- Claude Code: in `~/.claude/settings.json` it adds the telemetry `env` keys that point at aetop's local collector, and five hooks (`SessionStart`, `UserPromptSubmit`, `Stop`, `Notification` and `SessionEnd`) that run `aetop hook`.
- Codex: in `~/.codex/config.toml` it sets `notify` to `aetop hook turn`, and fills `[otel]` so Codex sends its logs to the collector. It turns the trace exporter off and keeps prompt logging off.

When Claude Code or Codex has no telemetry set, setup adds aetop's without asking. When telemetry already goes somewhere else, setup asks whether to overwrite it, and the default is yes. `--yes` overwrites it too. Pass `--keep-telemetry` to leave it as it is: aetop then reads that harness's transcripts only. `aetop uninstall` puts the overwritten values back.

Codex runs one program at the end of a turn. When another program is set there, setup asks to keep it, and the default is yes. aetop then starts that program after each turn with the arguments Codex sends. A failure in one does not stop the other. `aetop uninstall` puts the original setting back.

Restart the Claude Code and Codex sessions that were open before setup. A session reads its telemetry settings when it starts, and an older one sends nothing until you restart it. aetop still counts it from its transcript. `aetop status` shows how many Claude Code sessions from the last hour sent no telemetry.

Setup records every change in a manifest, `~/.ae/aetop/setup.json`. To undo setup, run:

```sh
aetop uninstall
```

It puts back each value setup changed, removes the files setup created, and deletes the manifest. Backups of the edited files stay in `~/.ae/aetop/backups/`. The manifest format is in [docs/setup-manifest-v1.md](setup-manifest-v1.md).

## Background service

The service keeps `aetop collect` running, so your data is current when you open the dashboard. It is on by default. It starts at login. On macOS and Linux it restarts 30 seconds after it stops. On Windows it does not restart, and the session hooks start a collector when none runs.

| | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Kind | launchd agent | systemd user unit | a value in the user's `Run` registry key, no admin rights needed |
| File | `~/Library/LaunchAgents/com.amplifiedengineer.aetop.plist` | `~/.config/systemd/user/aetop.service` | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\aetop` |
| Log | `~/.ae/aetop/collector.log` | the user journal | `~/.ae/aetop/collector.log` |

- **If `claude` moves:** run `aetop setup` again. The service keeps the PATH of the terminal that ran setup, and it needs `claude` to read the plan limits.
- **If a session already runs a collector:** the service waits for it to stop, then takes over.
- **If the machine has no user service manager:** setup skips the service, says so in one line and still succeeds. This happens in a container, or on Linux without a systemd user session.

While a collector of the same version runs, it reads the transcripts for the dashboard. When none runs, the dashboard reads them itself.

`aetop uninstall` stops and removes the service.

## Sync

Choose **Sync** in the wizard to add up the usage of several machines. It asks for the database URL, the token, a name for this machine and the accounts to send. A saved token works only for the database it belongs to. It tests the database before it goes on, so a wrong token shows on that screen. [Sync](sync.md) explains how to make the database and what leaves the machine. `aetop sync disable` turns it off.

## Setup in a script

```sh
aetop setup --yes                   # every default, service included
aetop setup --yes --no-daemon       # no service
aetop setup --yes --keep-telemetry  # leave telemetry that goes elsewhere
aetop setup --daemon                # service on, no question
aetop setup --dry-run               # print what would change, change nothing
```

`--yes` leaves sync as it is. To turn it on from a script, run `aetop sync enable --yes` with the options in [Sync](sync.md#set-it-up).

Without a terminal and without `--yes`, the service stays off unless you pass `--daemon`.

## Telemetry receiver

`aetop collect` listens on 127.0.0.1 only and stores API request cost and token rows, tool call timings and API errors from the JSON telemetry. It does not store prompts, tool content, paths, emails or user ids. The receiver checks a bearer token. Its default port is 47328, chosen once and then kept.

After `aetop setup`, the session hooks start the collector when none runs. Without the background service, it stops by itself after 30 minutes with no heartbeat or telemetry request. Without the receiver, every total still comes from the session transcripts. Where telemetry covers a request, it replaces the transcript values for that request only.
