<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Sync

Sync copies usage between your machines through a database you own. It is off until you run `aetop sync enable --remote <url> --account <key>`. Until then nothing talks to the network.

When on, `aetop sync push` sends only these columns of each usage row: event id, time, model, effort, the harness id (for example `codex`), the token counts and the cost. The account and the repo leave as salted hashes. The salt is stored in the same database, so anyone who can read it can test a guessed email or repo name against a hash. Session ids, branches, paths and emails never leave. Rows pushed before the harness id was sent carry no harness, and a machine that already pulled such a row keeps it without one, because a pull only updates the growing columns. The database token comes from the `AETOP_SYNC_TOKEN` environment variable, and aetop does not store it. `aetop sync disable` turns it off and keeps local data, and `aetop sync purge` also removes this machine's rows from the remote. Run `aetop sync --help` for all options. Synced cost is the transcript estimate, and requests only telemetry saw stay on the machine that saw them.

An `aetop account assign` or `undo` changes the local rows, and the next push sends them all again so the remote takes the new account. A row moved out of an allowed account is no longer sent, so the remote keeps its old label until you run `aetop sync purge`.
