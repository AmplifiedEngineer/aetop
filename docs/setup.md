<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Set up AE Agent Budget Dashboard

Run `aetop` once to see your history. It needs no setup to read transcripts. To add live telemetry, session state and plan limits, run:

```sh
aetop setup
```

In a terminal, setup is a wizard: choose the parts, confirm the files it changes, watch it apply, then read the result. It asks one more question when a harness already sends telemetry somewhere else. Without a terminal, or with `--yes`, `--harness` or `--daemon`, setup asks plain questions or none. It makes these changes:

- Claude Code: in `~/.claude/settings.json` it adds the telemetry `env` keys that point at aetop's local collector, and five hooks (`SessionStart`, `UserPromptSubmit`, `Stop`, `Notification` and `SessionEnd`) that run `aetop hook`.
- Codex: in `~/.codex/config.toml` it sets `notify` to `aetop hook turn`, and fills `[otel]` so Codex sends its logs to the collector. It turns the trace exporter off and keeps prompt logging off.

When Claude Code or Codex has no telemetry set, setup adds aetop's without asking. When telemetry already goes somewhere else, setup asks whether to overwrite it, and the default is yes. `--yes` overwrites it too. Pass `--keep-telemetry` to leave it as it is: aetop then reads that harness's transcripts only. `aetop uninstall` puts the overwritten values back.

Codex runs one program at the end of a turn. When another program is set there, setup keeps it. Run `aetop setup --harness codex` to get the question that replaces it, where the default is no.

Setup records every change in a manifest, `~/.ae/aetop/setup.json`. To undo setup, run:

```sh
aetop uninstall
```

It puts back each value setup changed, removes the files setup created, and deletes the manifest. Backups of the edited files stay in `~/.ae/aetop/backups/`. The manifest format is in [docs/setup-manifest-v1.md](setup-manifest-v1.md).

## Background service

Setup offers a service that keeps `aetop collect` running, so the store is current when you open the dashboard. On macOS it is a launchd agent, `~/Library/LaunchAgents/com.amplifiedengineer.aetop.plist`. On Linux it is a systemd user unit, `~/.config/systemd/user/aetop.service`. It starts at login, never stops for idle time, and restarts 30 seconds after any exit. The service file holds the PATH of the terminal that ran setup, so the collector finds `claude` for the plan limits. Run `aetop setup` again when `claude` moves to a folder that was not on it. It runs `aetop collect --idle-seconds 0 --wait`, so when a session already started a collector, the service waits for it to stop and then takes over, instead of exiting and restarting in a loop. The dashboard leaves reading transcripts to a running collector of the same version and reads them itself when none runs.

It is on by default. For scripts and other runs without a terminal:

```
aetop setup --yes                # every default, service included
aetop setup --yes --no-daemon    # no service
aetop setup --yes --keep-telemetry  # leave telemetry that goes elsewhere
aetop setup --daemon             # service on, no question
aetop setup --dry-run            # print what would change, change nothing
```

Without a terminal and without `--yes`, the service stays off unless you pass `--daemon`. A machine with no user service manager (a container, or Linux without a systemd user session) skips the service, prints one line, and setup still succeeds. `aetop uninstall` stops and removes the service. The collector writes its log to `~/.ae/aetop/collector.log` on macOS and to the user journal on Linux.

## Telemetry receiver

`aetop collect` listens on 127.0.0.1 only and stores API request cost and token rows, tool call timings and API errors from the JSON telemetry. It does not store prompts, tool content, paths, emails or user ids. The receiver checks a bearer token. Its default port is 47328, chosen once and then kept.

After `aetop setup`, the session hooks start the collector when none runs. Without the background service, it stops by itself after 30 minutes with no heartbeat or telemetry request. Without the receiver, every total still comes from the session transcripts. Where telemetry covers a request, it replaces the transcript values for that request only.
