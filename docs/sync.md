<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Sync

Sync adds up the usage of all your machines. Each machine sends its own numbers to a database you own, and copies the numbers of the others back. It is off until you turn it on, and until then none of your usage leaves the machine.

## When it helps

- **One plan, two computers.** Your plan limit counts both. Without sync, the cost panels on your laptop miss what your desktop spent.
- **A remote or cloud machine.** See what the agents there cost without a login to it.
- **A new computer.** The history of the old one shows up after the first sync.

Skip it when you work on one machine. aetop needs no database for that.

## Set it up

You need a [Turso](https://turso.tech) database. aetop creates its own tables in it.

1. Create the database, then read its URL and make a token:

   ```sh
   brew install tursodatabase/tap/turso
   turso auth login
   turso db create aetop
   turso db show --url aetop
   turso db tokens create aetop
   ```

2. On each machine, run `aetop setup` and choose **Sync**. Paste the URL and the token, then pick the accounts. aetop tests the database before it saves anything.

The background service then sends and receives every 15 minutes. `aetop setup` installs that service too.

### Without the wizard

1. Find the key of the account to sync:

   ```sh
   aetop account list
   ```

2. Turn sync on:

   ```sh
   export AETOP_SYNC_TOKEN=<token>
   aetop sync enable --remote <url> --account <key> --name laptop
   ```

   When the test of the database fails, aetop says why and saves nothing. `--name` is optional: it is what your other machines call this one.

3. Send and receive for the first time:

   ```sh
   aetop sync run
   ```

The token stays in `~/.ae/aetop/sync-token`, a file only you can read. The service needs it there, because a service does not see the variables of your shell. When `AETOP_SYNC_TOKEN` is set, it wins over the file.

## See it work

- **In the dashboard:** the footer shows `sync: 5m ago`, or `sync: failed`, on a screen at least 130 columns wide. Press `i` to read the error.
- **Switch machine:** press `x` to show another machine, or all of them. With all of them, the projects list one row for each other machine, such as `studio (synced)`, with its cost. Its repos, sessions and prompts stay on that machine. A machine without a name shows the start of its id.
- **In the shell:** `aetop sync status` shows the settings and the last result. `aetop sync test` connects to the database and changes nothing.

## Commands

| Command | What it does |
|---|---|
| `aetop sync enable` | tests the database and turns sync on. Run it again to change the accounts or the name |
| `aetop sync test` | checks that the database answers and the token works |
| `aetop sync run` | sends the new usage of this machine, then gets the others' |
| `aetop sync status` | on or off, and the last result |
| `aetop sync disable` | turns sync off, deletes the saved token and keeps local data |
| `aetop sync purge` | turns sync off and removes the rows and the name of this machine from the database |

Change how often the service syncs with `aetop config set sync.intervalMinutes 60`. With `0`, sync runs only when you run `aetop sync run`. Add `--help` after a command for its options.

## What leaves your machine

Sync sends these columns of each usage row:

- event id, time, model, effort and the harness id (for example `codex`)
- the token counts and the cost
- the account and the repo, as salted hashes

It also sends the random id of the machine, and the name when you set one with `--name`. The hostname and the name from `aetop machine --name` stay on the machine. Pass `--name ""` to remove a name you sent.

Prompts, replies, insights, session ids, branches, paths and emails never leave.

The salt is in the same database. Anyone who can read that database can test a guessed email or repo name against a hash.

## Good to know

- Synced cost is the estimate from transcripts. A request that only telemetry saw stays on the machine that saw it.
- `aetop account assign` and `undo` change the local rows, and the next push sends them all again.
- A row you move out of an allowed account is no longer sent. The remote keeps its old label until you run `aetop sync purge`.
- Rows pushed by an early version carry no harness. A machine that already pulled such a row keeps it that way.
