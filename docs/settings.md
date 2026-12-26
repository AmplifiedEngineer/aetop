<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Settings

Read and change them with `aetop config get|set|list`, for example `aetop config set usage.theme dark`. An invalid value is ignored with a warning. A missing one means the default.

| Key | Default | Values |
| --- | --- | --- |
| `usage.theme` | `default` | `default`, `spectrum`, `safe` (colors that stay apart with color blindness), `dark`, `light`, `mono` |
| `usage.maskAccount` | `true` | true or false |
| `usage.weekStart` | `monday` | `monday`, `sunday`, `saturday` |
| `usage.timeZone` | `local` | `local`, `utc` |
| `usage.telemetry` | `auto` | `auto`, `off` |
| `usage.priceRefresh` | `auto` | `auto`, `off` |
| `usage.budget.monthlyUsd` | `0` | number |
| `usage.budget.weeklyUsd` | `0` | number |
| `usage.ui.layout` | empty | text like `Charts=spend.daily,burnup\|tokens;Numbers=models,sessions`. A comma puts panels side by side, `\|` starts a row, and a row holds up to 3 panels. Press `e` to edit it on the dashboard |
| `usage.ui.state` | empty | text aetop writes to restore the screen setup |
| `collector.idleMinutes` | `30` | minutes of silence before the collector stops, 0 for never |
| `limits.claude.command` | empty | path of the `claude` program for the probe, empty to search `PATH` |
| `limits.claude.intervalMinutes` | `5` | minutes between two limit reads |

`usage.maskAccount` hides account names in the terminal view and the summary. `aetop --json` prints the full account key, which is often an email.

