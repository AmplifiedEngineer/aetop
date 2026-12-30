<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Settings

Read and change them with `aetop config get|set|list`, for example `aetop config set usage.theme dark`. An invalid value is ignored with a warning. A missing one means the default.

| Key | Default | Values |
| --- | --- | --- |
| `usage.theme` | `default` | `default`, `spectrum`, `safe` (colors that stay apart with color blindness), `dark`, `light` (white panels on a gray page), `mono` |
| `usage.maskAccount` | `true` | true or false |
| `usage.weekStart` | `monday` | `monday`, `sunday`, `saturday` |
| `usage.timeZone` | `local` | `local`, `utc` |
| `usage.telemetry` | `auto` | `auto`, `off` |
| `usage.priceRefresh` | `auto` | `auto`, `off` |
| `usage.budget.monthlyUsd` | `0` | number |
| `usage.budget.weeklyUsd` | `0` | number |
| `usage.ui.layout` | empty | the tabs and panels, see [Layout](#layout) |
| `usage.ui.state` | empty | text aetop writes to restore the screen setup |
| `history.days` | `30` | days aetop keeps a copy of each conversation, 0 to keep none and delete what it has |
| `insights.enabled` | `true` | true or false. `false` stops the [insights](dashboard.md#insights), and aetop then sends nothing to a model |
| `sync.intervalMinutes` | `15` | minutes between two syncs of the background service, 0 to sync only by command |
| `collector.idleMinutes` | `30` | minutes of silence before the collector stops, 0 for never |
| `limits.claude.command` | empty | path of the `claude` program for the probe, empty to search `PATH` |
| `limits.claude.intervalMinutes` | `5` | minutes between two limit reads |

`usage.maskAccount` hides account names in the terminal view and the summary. `aetop --json` prints the full account key, which is often an email.

## Layout

The easy way is to press `e` and [edit the layout on the dashboard](dashboard.md#edit-the-layout). To write it by hand, use this form:

```
Charts=burnup|models:2,hourly|spend,tokens;History=sessions,spend.daily|
```

`;` starts a tab, `|` starts a row, and `,` puts panels side by side. A `|` at the end keeps a tab with one row on one row. A row holds up to 3 panels of the same width. In a row of 2 panels, add `:2` to one of them to give it two thirds: `session.list,session.details:2`. An empty value is the default layout, and `none` is a layout with no tabs.

The default layout has the Charts, Breakdown and Sessions tabs. To add the History and Insights tabs, set every built in tab:

```
aetop config set usage.ui.layout 'Charts=burnup|models:2,hourly|spend,tokens;History=sessions,spend.daily|;Breakdown=breakdown.health,models:2|live,breakdown.tools:2|breakdown.skills,breakdown.agents,breakdown.projects;Sessions=session.list,session.details:2|;Insights=insights.savings,insights.prompts:2|insights.tools,insights.sessions:2'
```

| Name | Panel |
| --- | --- |
| `spend` | cost per day as a chart or a table, `v` switches |
| `spend.total`, `spend.model`, `spend.daily` | one spend view: the total, by model, or the table |
| `tokens` | tokens per day |
| `models` | cost and tokens per model |
| `burnup` | how much of a limit is used over its period |
| `hourly` | cost per hour over the last 24 hours |
| `live` | sessions active in the last 15 minutes |
| `sessions` | every session of the period, by day |
| `session.list` | the active sessions, then the others of the period, with their total cost and tokens |
| `session.details` | the figures of the session selected in a list of sessions, and its prompts with what each one cost |
| `session.conversation` | the last messages of the session selected in a list of sessions. In a row of 3, a screen under 120 columns leaves it out |
| `insights.savings` | what long pauses and large contexts added to the cost |
| `insights.prompts` | the costliest prompts across sessions |
| `insights.tools` | the tools with failed calls |
| `insights.sessions` | the costliest sessions, with what each could save |
| `breakdown` | projects, agents, skills, tools or health, `v` switches |
| `breakdown.projects`, `breakdown.agents`, `breakdown.skills`, `breakdown.tools`, `breakdown.health` | one breakdown view |
