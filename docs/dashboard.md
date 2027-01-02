<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Use the dashboard

Run `aetop`. Press `?` at any time for the full list of keys, and `q` to quit. For pictures of each part, see the [feature tour](features.md).

## What you see

The top of the screen is the same on every tab:

- **Title row:** the tabs, the period and the time. `Local` or `UTC` after the time says which zone every date and hour uses. Press `z` to switch.
- **Spend:** the cost of the period, the average per day and the change from the period before.
- **Today:** the cost, messages and tokens of today. It needs a screen at least 100 columns wide.
- **Limits:** how much of each plan limit you used, where your current pace ends, and when the limit resets. The white mark on the bar is how much of the period has passed.

Below it, each tab has its own panels:

| Tab | Shows |
| --- | --- |
| Charts | burn-up, models, spend per hour, spend per day and tokens per day |
| Breakdown | health, models, live sessions, tools, skills, agents and projects |
| Sessions | the active sessions, then the earlier ones, beside the details of the selected one |

More panels are ready to add, such as the sessions of each day, the cost of each day, and [what costs too much](#find-what-costs-too-much). Press `e` to [edit the layout](#edit-the-layout).

A blue border marks the panel your keys act on.

## Look at a session

Open the Sessions tab. The list on the left starts with the active sessions: `live` for one that works right now, and `idle` for one with a message in the last 15 minutes. The other sessions of the period follow, newest day first. Each row shows the project, and the total tokens and cost of the whole session. Move through the list with the arrow keys. The details follow.

Session details shows the whole life of that session, also when it started before the period on the screen: when it ran, its cost, and how many prompts, messages and tool calls it took. Under that, from top to bottom:

- **Context** is the number of tokens the agent reads again with each message. The scale is the first of 200K, 500K, 1M and 2M that holds the session. The colour goes from green to yellow to red as the context comes near the top of the scale. An arrow stands over each compaction, where the agent replaced its context with a summary. Pauses count as 10 minutes at most, so a night off does not stretch the chart.
- **Four bars** show the context now, the share of the prompt tokens that came from the cache, the share of the cost that went to answers, and the share of tool calls that worked. Codex does not record failed tool calls, so its sessions have no bar for them.
- **Cost by day**, or by hour for a session of one day.
- **What you paid for** splits the cost. `cache writes` is new context, `rereading` is context the cache already held, and `answers` is what the agent wrote. A warning counts the breaks of an hour or more after which the agent wrote the cache again, and what that cost.
- **Models**, with the agents, skills and tools the session used.
- **Costliest prompts** lists your prompts, dearest first. The cost of a prompt is every message from it until your next prompt, with the agents it started.
- **Insights** gives up to four tips on how to spend less, see [Insights](#insights).

The live sessions are read ahead in the background, a few at a time, so their details are ready when you select them. Another session shows its figures first and its transcript a moment later.

The charts need a panel of about 94 columns by 32 rows. A smaller panel shows the main figures as text, with the prompts under them.

To see the last messages on the dashboard as well, add the Conversation panel in the [layout editor](#edit-the-layout).

### Insights

About once an hour, the background service asks a small model for tips on each active session. A tip shows what it could save, or what the prompts it names cost. aetop measures the money itself, and the model only writes the words.

**It is on by default. To turn it off, run:**

```sh
aetop config set insights.enabled false
```

- **Who writes them:** the cheapest model you have, whichever agent the session ran in. With Codex installed, that is GPT Luna through `codex`, at about $0.0005 a run in our test. Without it, or when it cannot answer, it is Haiku through `claude`, at about $0.0010. When your Codex plan is at its usage limit, the heading says `by Haiku (Codex limit reached)`. They run on your own plan or key.
- **When:** a session gets tips when it has at least 20 messages and one of them is less than 2 hours old. aetop asks again after an hour, and only when the session went on.
- **What it sends:** the name of the project, the figures of the session as counts and shares of the cost, and up to 24 of your prompts, each cut to 200 characters. It takes out text that looks like a password or a key, and that check can miss one. It does not send replies or the output of tools.
- **What it keeps:** the tips stay in `history.db` on this machine for `history.days`, and sync does not send them. With `history.days` at `0` there are no insights.

The background service must run, see [Setup](setup.md). A panel with too few rows for both shows one tip in place of the costliest prompts.

## Find what costs too much

Four panels show what to change to spend less. They are not on the default tabs. Press `e`, then `n` for a new tab and `a` to add each one. They cover every session of the period on this machine, and follow the filter and the account. They ask no model.

- **Could save** adds up two costs you can avoid. A pause of an hour or more makes the agent write its context to the cache again. A context over 200K tokens costs more to read again with each message. The amounts are estimates.
- **Costliest prompts** lists up to 50 prompts, dearest first. The cost of a prompt is every message from it until your next prompt in that session.
- **Failed tool calls** counts the calls of each tool, how many failed, and the most failures in a row in one session. Codex does not record failed calls.
- **Costliest sessions** lists up to 50 sessions, with what each could save. `what helps` is the tip that saves most, for a session that has [tips](#insights).

Press `s` to sort by another column, and `Enter` to read the conversation of a prompt or a session. These panels read the sessions again about once a minute. The prompts and the tools come from the copy of your conversations that `history.days` keeps, so with `0` those two panels stay empty.

## Read what was said

Press `Enter` on a session to open its conversation in a large window over the dashboard: your prompts, the replies, and one line for each tool call. It draws the Markdown of each message (headings, lists, tables, quotes and code), and colours the code in fenced blocks that name a language. A `mermaid` block is drawn as a chart in boxes and lines, and stays as its source when aetop cannot draw it or it is wider than the window. Images in prompts and tool results show in the window, as real pictures in terminals with the Kitty, iTerm2 or Sixel protocol (Ghostty, Kitty, iTerm2, WezTerm) and as block characters in others. aetop does not keep a copy of them: once the transcript is gone, `[image]` stands in their place.

| Key | Does |
| --- | --- |
| `Up`, `Down`, or `k`, `j` | scroll one row |
| `Space`, `PgUp`, or `Ctrl-f`, `Ctrl-b` | scroll one page |
| `Ctrl-d`, `Ctrl-u` | scroll half a page |
| `n`, `N` | jump to your next or previous prompt |
| `t` | hide or show the tool calls |
| `g`, `G` | go to the start or the end |
| `r` | read the session again, for one that still runs |
| `Esc` | close the window |

aetop reads the conversation from the transcript that Claude Code or Codex keeps. It also keeps its own copy of the last 30 days, so you can still read a session after its transcript is gone. The copy leaves out the output of the tools, and stays on this machine: sync does not send it. Change the number of days with `aetop config set history.days 90`. With `0`, aetop keeps no copy and deletes the one it has.

## Keys

| Key | Does |
| --- | --- |
| `1` to `9` | show a tab |
| `Tab`, `Shift-Tab` | move to the next or previous panel |
| arrows | select a row, or a day in a chart |
| `r` | change the period: today, this week, this month, all |
| `W`, `M` | show last week or last month |
| `v` | change the view of a panel that has more than one |
| `s`, `S` | sort by the next column, or reverse the order |
| `Enter` | read the selected session, or filter by the row of another table |
| `/`, `c` | type a filter, or clear it |
| `i` | open the details: every figure behind the boxes |
| `p` | open the full Sessions list |
| `t` | change the color theme |
| `z` | switch between local time and UTC |
| `b` | set a monthly budget |
| `e` | edit the layout |
| `u`, `U` | show the next account, or all of them |
| `x` | show the next machine, or all of them |
| `o` | hide or show the account email |
| `R`, `B` | read usage and budget limits now |
| `X` | delete the usage history and read the transcripts again. It asks first and saves a copy in `~/.ae/aetop/backups`. Usage whose transcript is gone does not come back |

## Edit the layout

Press `e`. The dashboard stays on the screen with your own data, and each change shows at once.

| To | Do this |
| --- | --- |
| Select a panel | press the arrow keys, or click it |
| Move it | press `Shift` with an arrow, or drag it with the mouse |
| Add one | press `a`, use the arrows to try each panel, then `Enter` to keep it |
| Remove it | press `d` |
| Split or join its row | press `f` |
| Change its width | press `w`: half of the row, two thirds, one third |
| Change tab | press `Tab`, press its number, or click its name |
| Add, rename or delete a tab | press `n`, `r` or `x`. You can delete every tab, and the screen then says how to add one |
| Reorder the tabs | press `<` or `>` |
| Undo | press `u` |
| Go back to the default layout | press `R`, then `y` |

While you drag, the place where the panel will land lights up. Drop it on the middle of another panel to swap the two. Drop it on an edge to put it on that side.

aetop saves each change as you make it. Press `Esc` when you are done.

The screen has 3 equal columns. A row holds 1 panel over all of them, 2 panels as halves or as one third and two thirds, or 3 panels. A tab holds up to 4 rows and 8 panels. On a screen narrower than 120 columns, thirds become halves. If the screen is too short for all of them, the last row says how many are hidden and how tall the screen must be.

If your terminal does not send `Shift` with an arrow, use `H`, `J`, `K` and `L`.

## Where the numbers come from

aetop counts usage from the session history on your machine. With [telemetry](setup.md) on, it also knows the cost of each agent and skill, and how long each tool takes.

- `~` after a count means some or all of it comes from the session history, which does not say how long a call took. In front of a cost, it means part of the cost is an estimate.
- `n/a` means the session history does not hold that figure.
- `unpriced` in the title row names a model with no known price. Its cost counts as zero.

Telemetry starts with the next session you open. Usage from before that keeps its counts, without a cost per agent or skill.
