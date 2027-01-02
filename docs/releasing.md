<!--
SPDX-FileCopyrightText: 2026 Igor Santos
SPDX-License-Identifier: Apache-2.0
-->

# Releasing aetop

Pushing a tag `vX.Y.Z` runs `.github/workflows/release.yml`. GitHub refuses the tag until `release-gate` passed on that commit. That check needs every `ci` job, including the all-OS tests and the build. Nothing else releases aetop, and a person does only two things: set the version, then push the tag.

## How a release is made

`ci.yml` builds the release files, and a tag only publishes them. On a push to `main`, the `candidate` job checks whether `v<version>` of `Cargo.toml` has a published release. If not, the commit is a release candidate: the tests run on every OS and `build` makes six archives: `aetop-X.Y.Z-<target>.tar.gz` for each of `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-apple-darwin` and `aarch64-apple-darwin`, and `aetop-X.Y.Z-<target>.zip` with `aetop.exe` for `x86_64-pc-windows-msvc` and `aarch64-pc-windows-msvc`. `scripts/package-release.sh` writes them. The shared `rust-build.yml` workflow attests each archive. A pull request runs Linux only.

## What a tag does

1. `release` finds the successful `ci` run of the tagged commit, downloads its archives and checks each attestation and the version of the Linux binary. It adds `SHA256SUMS`, drafts the release, attests the files again so the signer is `release.yml`, and publishes the release as the latest. Nothing is compiled. `install.sh` checks that signer. While the repository is private, `release` is skipped, and so are the jobs after it.
2. `verify` downloads the published release on Linux, runs `install.sh` into a temporary folder with `AETOP_REQUIRE_ATTESTATION=1` and runs `aetop --version`.
3. `prepare` writes the new `Formula/aetop.rb` with the script of `homebrew-tap` and the new `aetop.json` with the script of `nix`. It holds no secret.
4. `packages` runs in the `cicd` environment, gets an app token for each repo and opens a pull request there with auto-merge on. It does not wait for the merge. Check later that both pull requests merged.

A published release is never built or uploaded again, and a tag is never moved.

## Repository settings a release needs

- A ruleset protects `v*` tags, so nobody can move or delete one.
- The `Release needs green CI` tag ruleset requires `release-gate` and has no bypass.
- The organization secrets `BOT_APP_CLIENT_ID` and `BOT_APP_PRIVATE_KEY` are shared with this repository through the `cicd` environment. The app is installed on `homebrew-tap` and `nix` with `contents: write` and `pull_requests: write`.
- The Homebrew formula and the Nix file still list three targets. Intel Macs get an archive from the release, but not yet a package.

## Cut a release

1. Open a pull request that sets `version` in `[workspace.package]` of `Cargo.toml` and updates `Cargo.lock`. Merge it.
2. Wait until `release-gate` on the merge commit is green, with the `build` job done. If a job failed, fix it or rerun it first.
3. Tag the merge commit and push the tag. `Reference update failed` or a rejected push means `release-gate` is missing, still running or red:

   ```bash
   git switch main && git pull --ff-only
   git tag -s vX.Y.Z -m vX.Y.Z
   git push origin vX.Y.Z
   ```

4. Watch the run. When `verify` is green, the release is installable. When the pull requests of `packages` merge, `brew install amplifiedengineer/tap/aetop` and `nix profile install github:amplifiedengineer/nix#aetop` follow.

A run that failed before the release was published leaves nothing public, or a draft that the next run reuses. If the artifacts of the `ci` run expired (they last 90 days), release a new version, because GitHub does not rerun old runs. If the code must change, ship the next patch tag, since the tag itself is never moved.

## A bad release

Release tags are protected and never moved or deleted.

1. Mark the release as a pre-release on GitHub: `gh release edit vX.Y.Z --prerelease`. GitHub then names the previous release as the latest.
2. Check `gh release view --json tagName --jq .tagName` prints the previous tag. `install.sh`, the tap and the Nix flake take the latest release that is not a pre-release, so `install.sh` moves back to it at once. The tap and the flake never downgrade. If they already carry the bad release, they stay there until the fix ships.
3. Fix the problem and ship it as the next patch tag.

Do not delete the bad release or its assets. People may have installed it, and its attestations stay valid.
