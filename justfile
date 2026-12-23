# SPDX-FileCopyrightText: 2026 Igor Santos
# SPDX-License-Identifier: Apache-2.0

# Lists the recipes.
default:
    @just --list

# Same checks as the ci workflow, minus the tests.
lint: fmt clippy clippy-no-panic

fmt:
    cargo fmt --all --check

clippy:
    cargo clippy --locked --workspace --all-targets -- -D warnings

# unwrap and expect are errors outside tests, so this covers only the library and the binary.
clippy-no-panic:
    cargo clippy --locked --workspace --lib --bins -- -D warnings -D clippy::unwrap_used -D clippy::expect_used

test:
    cargo test --locked --workspace

# Every relative link and anchor in the docs resolves. Reads files only.
docs-check:
    node scripts/check-docs.mjs
    node --test scripts/check-docs.test.mjs

# The installer's attestation check, against a stub gh. No network.
install-check:
    node --test scripts/install.test.mjs
    node --test scripts/codex-otlp/capture.test.mjs

# Advisories, licenses and sources of the locked packages.
deny:
    cargo deny check

# Everything the ci workflow runs.
check: lint test docs-check install-check
