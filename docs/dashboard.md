<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Use the dashboard

Run `aetop`. Press `?` at any time for the full list of keys, and `q` to quit.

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
| History | the sessions of each day, beside the cost of each day |
| Breakdown | health, tools, agents, projects, models and skills |
| Sessions | the sessions running now, the details of the selected one, and the sessions of each day |

A blue border marks the panel your keys act on.

## Look at a session

Open the Sessions tab. Select a session with the arrow keys, in Live sessions or in Sessions per day. Press `Tab` to move between the two lists.

Session details shows the whole life of that session, also when it started before the period on the screen: when it ran, its cost, messages and tokens, its models, and the agents and skills it used. Context is the size of the newest prompt.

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
| `Enter` | filter by the selected row, press again to undo |
| `/`, `c` | type a filter, or clear it |
| `i` | open the details: every figure behind the boxes |
| `p` | open the full Sessions list |
| `t` | change the color theme |
| `z` | switch between local time and UTC |
| `b` | set a monthly budget |
| `e` | edit the layout |

## Edit the layout

Press `e`. The dashboard stays on the screen with your own data, and each change shows at once.

| To | Do this |
| --- | --- |
| Select a panel | press the arrow keys, or click it |
| Move it | press `Shift` with an arrow, or drag it with the mouse |
| Add one | press `a`, use the arrows to try each panel, then `Enter` to keep it |
| Remove it | press `d` |
| Split or join its row | press `f` |
| Change tab | press `Tab`, press its number, or click its name |
| Add, rename or delete a tab | press `n`, `r` or `x` |
| Reorder the tabs | press `<` or `>` |
| Undo | press `u` |
| Go back to the default layout | press `R`, then `y` |

While you drag, the place where the panel will land lights up. Drop it on the middle of another panel to swap the two. Drop it on an edge to put it on that side.

aetop saves each change as you make it. Press `Esc` when you are done.

A row holds up to 3 panels, and a tab holds up to 4 rows and 8 panels. If the screen is too short for all of them, the last row says how many are hidden and how tall the screen must be.

If your terminal does not send `Shift` with an arrow, use `H`, `J`, `K` and `L`.

## Where the numbers come from

aetop counts usage from the session history on your machine. With [telemetry](setup.md) on, it also knows the cost of each agent and skill, and how long each tool takes.

- `~` after a count means it comes from the session history alone. In front of a cost, it means part of the cost is an estimate.
- `n/a` means the session history does not hold that figure.
- `unpriced` in the title row names a model with no known price. Its cost counts as zero.

Telemetry starts with the next session you open. Usage from before that keeps its counts, without a cost per agent or skill.
