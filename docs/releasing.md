<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Releasing aetop

Pushing a tag `vX.Y.Z` runs `.github/workflows/release.yml`. Nothing else
releases aetop, and a person does only two things: set the version, then push
the tag.

## What a tag does

1. `test` runs `cargo test --locked --workspace` on Linux and macOS.
2. `draft` checks that the tag matches the version in `Cargo.toml` and that
   the tagged commit is on the default branch, then opens a draft release.
3. `build` builds five targets, ad-hoc signs the macOS binaries, packs
   `aetop-X.Y.Z-<target>.tar.gz` and attests it. The targets are
   `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl`,
   `aarch64-unknown-linux-musl` and `x86_64-pc-windows-msvc`.
4. `publish` checks every archive against its attestation, writes and attests
   `SHA256SUMS`, and publishes the release as the latest.
5. `verify` downloads the published release on Linux and macOS, checks the
   checksums and attestations, runs `install.sh` into a temporary folder and
   runs `aetop --version`.
   While the repository is private, `draft` is skipped, so nothing is drafted,
   built or published and the jobs after it are skipped too.
6. `homebrew` starts the tap workflow and waits until `Formula/aetop.rb`
   points at the release. It is skipped while the repository is private,
   because the tap cannot read a private repository's releases.

A published release is never built or uploaded again, and a tag is never
moved.

## Before the first release

- Protect `v*` tags with a ruleset, so nobody can move or delete one.
- Set the `BOT_APP_CLIENT_ID` and `BOT_APP_PRIVATE_KEY` secrets on the `cicd`
  environment. The app needs the tap installed with `actions: write` and
  `contents: read`. Without them `homebrew` stops with a notice.
- While the repository is private, `install.sh`, which reads the public API,
  and the tap cannot see a release. Public installs start when it is public.
- In `amplifiedengineer/homebrew-tap`, teach `.github/scripts/bump-formula.sh`
  and `.github/scripts/latest-release.sh` the `aetop` formula, and add it to
  the `release` workflow matrix. It follows the Helios pattern: releases of
  `amplifiedengineer/aetop`, tag prefix `v`, asset
  `aetop-<version>-<target>.tar.gz` holding the `aetop` binary. The bump script
  creates `Formula/aetop.rb` from its template at the first release.
- The Nix flake in `amplifiedengineer/nix` is not updated by this workflow. It
  has no aetop package yet. Add the package and a render step to this workflow
  together, in a later change.

## Cut a release

1. Open a pull request that sets `version` in `[workspace.package]` of
   `Cargo.toml` and updates `Cargo.lock`. Merge it.
2. Tag the merge commit and push the tag:

   ```bash
   git switch main && git pull --ff-only
   git tag -s vX.Y.Z -m "aetop X.Y.Z"
   git push origin vX.Y.Z
   ```

3. Watch the run. When `verify` is green, the release is installable. When
   `homebrew` is green, so is `brew install amplifiedengineer/tap/aetop`.

To rehearse on a fork, push the default branch and then the tag to the fork.
The run uses the fork's repository for the release, the attestations and the
`install.sh` check. `homebrew` has no secrets or is private there, and stops.

A run that failed before `publish` leaves a draft release. Run the failed jobs
again: the draft is reused. If the code must change, delete the draft and ship
the next patch tag, since the tag itself is never moved.

## A bad release

Release tags are protected and never moved or deleted.

1. Mark the release as a pre-release on GitHub:
   `gh release edit vX.Y.Z --prerelease`. GitHub then names the previous
   release as the latest.
2. Check `gh release view --json tagName --jq .tagName` prints the previous
   tag. `install.sh` and the tap always take the latest release that is not a
   pre-release, so `install.sh` moves back to it at once. The tap never
   downgrades, so a formula it already bumped to the bad release stays there
   until the fix ships.
3. Fix the problem and ship it as the next patch tag.

Do not delete the bad release or its assets. People may have installed it, and
its attestations stay valid.
