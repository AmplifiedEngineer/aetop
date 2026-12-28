<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Sync

Sync copies usage between your machines through a database you own. It is off until you turn it on, and until then none of your usage leaves the machine.

```sh
aetop sync enable --remote <url> --account <key>
aetop sync run       # send this machine's usage, then get the others'
aetop sync status    # on or off, and the last result
aetop sync disable   # turn it off, keep local data
aetop sync purge     # also remove this machine's rows from the remote
```

The database token comes from the `AETOP_SYNC_TOKEN` environment variable. When it is set, `aetop sync enable` also saves it to `~/.ae/aetop/sync-token`, a file only you can read, and `aetop sync disable` deletes that file. The variable wins over the file.

The background service then syncs on its own every 15 minutes. Change that with `aetop config set sync.intervalMinutes 60`, or set `0` to sync only when you run `aetop sync run`. `aetop sync status` shows the last result. Run `aetop sync --help` for every option.

## What leaves your machine

Sync sends these columns of each usage row, and nothing else:

- event id, time, model, effort and the harness id (for example `codex`)
- the token counts and the cost
- the account and the repo, as salted hashes

Session ids, branches, paths and emails never leave.

The salt is in the same database. Anyone who can read that database can test a guessed email or repo name against a hash.

## Good to know

- Synced cost is the estimate from transcripts. A request that only telemetry saw stays on the machine that saw it.
- `aetop account assign` and `undo` change the local rows, and the next push sends them all again.
- A row you move out of an allowed account is no longer sent. The remote keeps its old label until you run `aetop sync purge`.
- Rows pushed by an early version carry no harness. A machine that already pulled such a row keeps it that way.
