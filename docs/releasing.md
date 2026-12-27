<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Releasing aetop

Pushing a tag `vX.Y.Z` runs `.github/workflows/release.yml`. GitHub refuses the tag until `release-gate` passed on that commit. That check needs every `ci` job, on Linux and macOS. Nothing else releases aetop, and a person does only two things: set the version, then push the tag.

## What a tag does

1. `draft` checks that the tag matches the version in `Cargo.toml` and that the tagged commit is on the default branch, then opens a draft release. While the repository is private, `draft` is skipped, so nothing is drafted, built or published, and the jobs after it are skipped too.
2. `build` builds three targets, ad-hoc signs the macOS binaries, packs `aetop-X.Y.Z-<target>.tar.gz` and attests it. The targets are `aarch64-apple-darwin`, `x86_64-unknown-linux-musl`, and `aarch64-unknown-linux-musl`.
3. `publish` checks every archive against its attestation, writes and attests `SHA256SUMS`, and publishes the release as the latest.
4. `verify (ubuntu-latest)` and `verify (macos-latest)` download the published release, check the checksums and attestations, run `install.sh` into a temporary folder and run `aetop --version`. Only the Linux one holds back the next two steps, so a wait for a macOS runner does not delay them.
5. `homebrew` starts the tap workflow and waits until `Formula/aetop.rb` points at the release. It is skipped while the repository is private, because the tap cannot read a private repository's releases.
6. `nix` starts the `release` workflow of `amplifiedengineer/nix` and waits until `aetop.json` there carries the release. It runs beside `homebrew` and is skipped in the same case.

A published release is never built or uploaded again, and a tag is never moved.

## Repository settings a release needs

- A ruleset protects `v*` tags, so nobody can move or delete one.
- The `Release needs green CI` tag ruleset requires `release-gate` and has no bypass.
- The organization secrets `BOT_APP_CLIENT_ID` and `BOT_APP_PRIVATE_KEY` are shared with this repository. The app is installed on `homebrew-tap` and `nix` with `actions: write` and `contents: read`. Without the secrets `homebrew` and `nix` stop with a notice.

## Cut a release

1. Open a pull request that sets `version` in `[workspace.package]` of `Cargo.toml` and updates `Cargo.lock`. Merge it.
2. Wait until `release-gate` on the merge commit is green. If a job failed, fix it or rerun it first.
3. Tag the merge commit and push the tag. `Reference update failed` or a rejected push means `release-gate` is missing, still running or red:

   ```bash
   git switch main && git pull --ff-only
   git tag -s vX.Y.Z -m "aetop X.Y.Z"
   git push origin vX.Y.Z
   ```

4. Watch the run. When both `verify` jobs are green, the release is installable on both systems. A red macOS job after `homebrew` is green means a bad release is already published: see below. When `homebrew` is green, so is `brew install amplifiedengineer/tap/aetop`. When `nix` is green, so is `nix profile install github:amplifiedengineer/nix#aetop`.

To rehearse on a fork, push the default branch and then the tag to the fork. A fork has no tag ruleset, so check its `ci` run yourself. The run uses the fork's repository for the release, the attestations and the `install.sh` check. `homebrew` and `nix` have no secrets there, and stop.

A run that failed before `publish` leaves a draft release. Run the failed jobs again: the draft is reused. If the code must change, delete the draft and ship the next patch tag, since the tag itself is never moved.

## A bad release

Release tags are protected and never moved or deleted.

1. Mark the release as a pre-release on GitHub: `gh release edit vX.Y.Z --prerelease`. GitHub then names the previous release as the latest.
2. Check `gh release view --json tagName --jq .tagName` prints the previous tag. `install.sh`, the tap and the Nix flake take the latest release that is not a pre-release, so `install.sh` moves back to it at once. The tap and the flake never downgrade. If they already carry the bad release, they stay there until the fix ships.
3. Fix the problem and ship it as the next patch tag.

Do not delete the bad release or its assets. People may have installed it, and its attestations stay valid.
