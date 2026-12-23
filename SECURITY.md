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

aetop reads the session history of your coding agents, and it can read the Claude Code login token. The sections below say what it does with each, and what it never does.

### The Claude Code login token

aetop can fetch your plan limits from Anthropic with the login token Claude Code keeps in the macOS Keychain. These rules hold for the token:

1. Consent first. The token source runs only when `limits.claude.tokenFetch` is `true`. A typed yes in `aetop setup` sets it, and so does `aetop config set`. Unset means off, `aetop setup --yes` leaves it unset, and `aetop uninstall` removes it.
2. The source of the token is the Keychain item with service `Claude Code-credentials` and the macOS user name as the account. aetop reads it through `/usr/bin/security`. The second item, with account `unknown`, holds only MCP tokens and is not read.
3. aetop reads the token before every call and drops it after the call. It never refreshes, logs, stores, caches or syncs it, and it never puts it in an error message.
4. aetop sends the token only to `api.anthropic.com`, over TLS, in the `Authorization` header of one request.
5. The call uses its own HTTP agent with redirects off. A fixed host check runs before the header is added, so no other host can receive it. The agent follows the same proxy rule as the shared agent, because Claude Code sends this token through the same proxy.
6. An expired token, or any failure, gives no reading, and aetop falls back to the `/usage` probe. It does not try to renew the token.
7. This source works on macOS only. On Linux and Windows it returns nothing.

A test fails when any Rust source file other than `crates/aetop/src/harness/claude_code/limits/token.rs` names the Anthropic API host.

### Files and the collector

- aetop's folder `~/.ae/aetop/` has mode `0700`, and the database, the setup manifest and the collector state have mode `0600`. The manifest and the state can hold the collector's bearer token.
- The telemetry collector listens on 127.0.0.1 only and checks a bearer token on every request to a known path. It never stores prompts, tool content, paths, emails or user ids from telemetry.
- `aetop status`, `aetop doctor` and `aetop account fingerprint` never print a token, email, name or id.
- `aetop setup` edits files of other tools only through its manifest, so `aetop uninstall` can put each value back. It keeps a backup of every file it edits.

### Sync

Sync is off until you set `sync.remote`. It then sends only an allowlist of usage columns. The account and the repo leave as salted hashes (the salt sits in the same database, so a reader of it can test guesses), and session ids, branches, paths and emails never leave. The database token comes from the `AETOP_SYNC_TOKEN` environment variable, is never stored and prints as `[redacted]`.

### Releases

Release archives come with a `SHA256SUMS` file and a build attestation. `install.sh` checks the checksum, and the attestation when `gh` can check it. Set `AETOP_REQUIRE_ATTESTATION=1` to stop the install unless the attestation verifies.
