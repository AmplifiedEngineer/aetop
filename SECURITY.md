<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Security

## Report a vulnerability

Do not open a public issue for a security problem. Use [private vulnerability reporting](https://github.com/amplifiedengineer/aetop/security/advisories/new) on the repository. Say what you found, which version it affects and how to reproduce it. Do not put a real token, email or account id in the report.

## Supported versions

Only the latest release gets fixes.

## What aetop touches

aetop reads the session history of your coding agents. It does not read the Claude Code login token from the Keychain. The one exception is `aetop account fingerprint`: it reads `CLAUDE_CODE_OAUTH_TOKEN` to print a short one-way hash, and it does not store or send the token. The sections below say what it does with each, and what it never does.

### Plan limits

aetop gets your Claude Code plan limits from the `/usage` command of the `claude` program and from the shared rate limits file. It does not read the Keychain and it does not call Anthropic itself. A test fails when a Rust source file names the Anthropic API host or the Keychain item of the token.

### Conversations

aetop keeps a copy of your prompts, the replies and one line for each tool call in `~/.ae/aetop/history.db`, mode `0600`, for `history.days` days (30 by default). The copy is not encrypted, and it stays on your machine. Sync never sends it. `aetop config set history.days 0` keeps no copy and deletes the one aetop has.

### Insights

About once an hour, the background service sends the figures and up to 24 shortened prompts of each active session to a small model, through the `claude` or `codex` program on your machine. It takes out text that looks like a password or a key, but it cannot find every one. The run has no tools and keeps no session. It is on by default. `aetop config set insights.enabled false` turns it off.

### Files and the collector

- aetop's folder `~/.ae/aetop/` has mode `0700`, and the database, the setup manifest and the collector state have mode `0600`. The manifest and the state can hold the collector's bearer token.
- The telemetry collector listens on 127.0.0.1 only and checks a bearer token on every request to a known path. It never stores prompts, tool content, paths, emails or user ids from telemetry.
- `aetop status`, `aetop doctor` and `aetop account fingerprint` never print a token, email, name or id.
- `aetop setup` edits files of other tools only through its manifest, so `aetop uninstall` can put each value back. It keeps a backup of every file it edits.

### Sync

Sync is off until you set `sync.remote`. It then sends only an allowlist of usage columns, the random id of the machine and, when you set one with `aetop sync enable --name`, its name. The account and the repo leave as salted hashes (the salt sits in the same database, so a reader of it can test guesses), and session ids, branches, paths and emails never leave. The database token comes from the `AETOP_SYNC_TOKEN` environment variable and prints as `[redacted]`. `aetop sync enable` saves it to `~/.ae/aetop/sync-token` with mode 0600 for the background service, and `aetop sync disable` deletes it.

### Releases

Release archives come with a `SHA256SUMS` file and a build attestation. `install.sh` checks the checksum, and the attestation when `gh` can check it. Set `AETOP_REQUIRE_ATTESTATION=1` to stop the install unless the attestation verifies.
