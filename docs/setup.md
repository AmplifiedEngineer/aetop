<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Set up aetop

Run `aetop` once to see your history. It needs no setup to read transcripts. To add live telemetry, session state and plan limits, run:

```sh
aetop setup
```

Setup asks which harness to set up, then makes these changes:

- Claude Code: in `~/.claude/settings.json` it adds the telemetry `env` keys that point at aetop's local collector, and five hooks (`SessionStart`, `UserPromptSubmit`, `Stop`, `Notification` and `SessionEnd`) that run `aetop hook`.
- Codex: in `~/.codex/config.toml` it sets `notify` to `aetop hook turn`, and fills `[otel]` so Codex sends its logs to the collector. It turns the trace exporter off and keeps prompt logging off.

Setup asks before it replaces something that is not aetop's, such as a program Codex already runs at the end of a turn. For Claude Code it also asks whether aetop may read your login token to fetch plan limits (see [Plan limits](../README.md#plan-limits)). Pass `--harness claude`, `--harness codex` or `--yes` to skip the questions. `--yes` takes the default answer: it replaces nothing and leaves the login token off.

Setup records every change in a manifest, `~/.ae/aetop/setup.json`. To undo setup, run:

```sh
aetop uninstall
```

It puts back each value setup changed, removes the files setup created, and deletes the manifest. Backups of the edited files stay in `~/.ae/aetop/backups/`. The manifest format is in [docs/setup-manifest-v1.md](setup-manifest-v1.md).

## Telemetry receiver

`aetop collect` listens on 127.0.0.1 only and stores API request cost and token rows, tool call timings and API errors from the JSON telemetry. It does not store prompts, tool content, paths, emails or user ids. The receiver checks a bearer token. Its default port is 47328, chosen once and then kept.

After `aetop setup`, the session hooks start the collector when none runs. It stops by itself after 30 minutes with no heartbeat or telemetry request. Without the receiver, every total still comes from the session transcripts. Where telemetry covers a request, it replaces the transcript values for that request only.
