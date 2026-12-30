<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Feature tour

AE Agent Budget Dashboard shows what Claude Code and Codex cost you, from the session history already on your machine. This page walks through every part of it. To learn the keys, read [Use the dashboard](dashboard.md).

Every picture uses sample data.

| You want to | Go to |
| --- | --- |
| See if you will hit a plan limit | [Plan limits and pace](#plan-limits-and-pace) |
| See where the money goes | [Charts](#charts), [History](#history), [Breakdown](#breakdown) |
| Follow or read one session | [Sessions](#sessions), [Conversations](#read-a-conversation) |
| Arrange the screen your way | [Your own layout](#your-own-layout) |
| Use the numbers in a script | [Text and JSON](#text-and-json) |

## Plan limits and pace

The boxes at the top are on every tab: the spend of the period, the spend of today, and the limits that need your attention. A limit says how much you used, when it resets, and where your current pace ends. The bar changes from green to red as you come near the limit. The mark on it is how much of the period has passed. When the bar is ahead of the mark, you use the limit too fast.

Press `i` to see every limit with its figures, and this period next to the one before.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/details-light.svg"><img alt="The details window with every limit and its figures" src="images/aetop/details-dark.svg"></picture>

No plan limit? Press `b` and set a monthly budget. The dashboard then measures your spend against it in the same way.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/budget-light.svg"><img alt="The window that asks for a monthly budget" src="images/aetop/budget-dark.svg"></picture>

## Charts

The first tab answers two questions: how fast do you spend, and on which model.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/charts-light.svg"><img alt="The Charts tab" src="images/aetop/charts-dark.svg"></picture>

- **Burn-up** draws how much of a limit is used over its period, with a projection to the end.
- **Models** compares the cost of each model with the period before.
- **Spend per hour** covers the last 24 hours and names the peak.
- **Spend per day** splits each day by model. Press `v` for the total or a table.
- **Tokens per day** shows the volume behind the cost.

Press `r` to change the period: today, this week, this month or all of it.

## History

This tab is off by default, see [Layout](settings.md#layout). The sessions of each day, beside the cost of each day. Sort by any column with `s`, and turn the order around with `S`.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/history-light.svg"><img alt="The History tab" src="images/aetop/history-dark.svg"></picture>

## Breakdown

Which model, agent, skill, project or tool the cost comes from.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/breakdown-light.svg"><img alt="The Breakdown tab" src="images/aetop/breakdown-dark.svg"></picture>

- **Health** counts API errors, retries, tool errors and cache hits, with the change from the period before.
- **Models** shows the messages, tokens and cost of each model, with the change from the period before.
- **Live sessions** shows what runs right now.
- **Tools** shows the calls, the error rate and the time of each tool.
- **Skills** and **Agents** show the requests, tokens and cost of each one.
- **Projects** adds up each repo.

Agent and skill costs, error rates and times need telemetry, which `aetop setup` turns on. Without it, you still see how often each one ran.

Press `Enter` on a project or a model to filter the whole dashboard by it, or `/` to type a filter. Press `c` to clear it.

## Sessions

Every session of the period in one list, with the active ones first. A session is `live` while it works, and `idle` when its last message is less than 15 minutes old. The details beside the list follow the selected row:

- how the context grew, in green, yellow and red, with an arrow over each compaction
- how much of the prompts came from the cache, how much of the cost went to answers, and how many tool calls worked
- the cost by day or hour, by model, and by what you paid for: new context, context read again, or answers
- the long breaks after which the agent had to write the cache again, and what they cost
- tips on how to spend less, with what each could save
- your costliest prompts

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/sessions-light.svg"><img alt="The Sessions tab: the list of sessions beside the context chart, the costs and the costliest prompts of one" src="images/aetop/sessions-dark.svg"></picture>

### Insights

About once an hour, a small model reads the figures and the prompts of each active session and writes up to four tips. aetop measures the savings itself. This is on by default. To turn it off, run `aetop config set insights.enabled false`. [Insights](dashboard.md#insights) lists what it sends.

### Read a conversation

Press `Enter` on a session to read what was said: your prompts, the replies, and one line for each tool call. Scroll with the arrow keys or `j` and `k`. Press `n` to jump to your next prompt, and `t` to hide the tool calls.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/conversation-light.svg"><img alt="A conversation in a window over the dashboard" src="images/aetop/conversation-dark.svg"></picture>

aetop keeps its own copy of the last 30 days, so a session stays readable after Claude Code or Codex deletes its transcript. The copy leaves out the output of the tools and stays on your machine. [Settings](settings.md) says how to keep more days, or none.

## Insights

This tab is off by default, see [Layout](settings.md#layout). What to change to spend less, across every session of the period: the cost of long pauses and large contexts, your costliest prompts and sessions, and the tools that fail most. Press `Enter` on a prompt or a session to read its conversation. The figures come from the files on your machine, and no model reads them. [Find what costs too much](dashboard.md#find-what-costs-too-much) explains each panel.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/insights-light.svg"><img alt="The Insights tab: what could be saved, the costliest prompts and sessions, and the failed tool calls" src="images/aetop/insights-dark.svg"></picture>

## Your own layout

Press `e` to edit the dashboard in place. Move a panel with `Shift` and an arrow, or drag it with the mouse. The screen has 3 equal columns, and `w` changes how many a panel takes.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/layout-editor-light.svg"><img alt="The layout editor on the dashboard" src="images/aetop/layout-editor-dark.svg"></picture>

Press `a` to add a panel. Each one shows on the tab with your own figures before you keep it.

<picture><source media="(prefers-color-scheme: light)" srcset="images/aetop/add-panel-light.svg"><img alt="The layout editor adding a panel to a tab" src="images/aetop/add-panel-dark.svg"></picture>

You can add, rename and reorder tabs too. aetop saves each change as you make it, and `u` takes it back. [Edit the layout](dashboard.md#edit-the-layout) lists every key.

## Themes

Press `t` to change the colors: `default`, `spectrum`, `dark`, `light`, `mono`, and `safe`, whose colors stay apart with color blindness. `NO_COLOR` works as well.

## Accounts and machines

- **Accounts:** with one Claude login, the dashboard adds up that login and Codex. With several logins it opens on the newest one. Press `u` to show one account or all of them. Codex names no account, so its usage is under `unknown`. `aetop account` names an account, or moves events to another one.
- **Machines:** [Sync](sync.md) adds up the usage of your machines through a database you own, and the footer says when it last worked. It is off until you turn it on. It sends token counts, costs and salted hashes, and never your prompts.

## Always up to date

`aetop setup` can install a background service, so your data is current when you open the dashboard. Setup shows each file it changes before it changes it, and `aetop uninstall` puts everything back. [Set up](setup.md) has the details.

## Text and JSON

The same numbers, without opening the dashboard:

```sh
aetop --summary               # a text summary
aetop --json --range today    # JSON for a script
```

This prints the cost of each repo over the last 30 days:

```sh
aetop --json --range 30d | jq -r '.groups.repo[] | "\(.key) \(.cost_usd)"'
```

## Private by default

aetop reads files on your machine, and its telemetry receiver listens on 127.0.0.1 only. It makes one download, the public model price list, and you can turn that off. [Privacy](../README.md#privacy) lists everything it reads, sends and stores.
