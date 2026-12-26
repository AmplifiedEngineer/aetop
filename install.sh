#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Igor Santos
# SPDX-License-Identifier: Apache-2.0
#
# Installer for AE Agent Budget Dashboard (aetop), the usage dashboard for Claude Code and Codex.
#
#   curl -fsSL https://raw.githubusercontent.com/amplifiedengineer/aetop/main/install.sh | bash
#
# It downloads aetop-<version>-<target>.tar.gz from the latest release, or from
# the release named by AETOP_REF (a tag such as v1.2.3), and checks its line in
# SHA256SUMS, its build attestation when gh can check it, and `aetop --version`.
# Then it installs aetop into AETOP_BIN_DIR (default $HOME/.local/bin). Nothing
# else runs.
#
# The latest release is the newest one that is not a draft or a pre-release,
# so a release marked as a pre-release is skipped. A branch or a commit has no
# binary, so AETOP_REF refuses it.
set -euo pipefail

# The attestation check compares this name with upper and lower case.
readonly RELEASE_REPO="AmplifiedEngineer/aetop"
readonly API_BASE="https://api.github.com/repos/$RELEASE_REPO"
readonly DOWNLOAD_BASE="https://github.com/$RELEASE_REPO/releases/download"
readonly BIN_NAME=aetop
readonly SUMS_NAME=SHA256SUMS
readonly CONNECT_TIMEOUT_SECS=15
readonly API_MAX_TIME_SECS=30
readonly DOWNLOAD_MAX_TIME_SECS=300
readonly CURL_SAFE=(--proto '=https' --proto-redir '=https' --tlsv1.2 --connect-timeout "$CONNECT_TIMEOUT_SECS")
AETOP_BIN_DIR="${AETOP_BIN_DIR:-$HOME/.local/bin}"
REF="${AETOP_REF:-}"
STAGE=""
BIN_TMP=""

if [ -t 1 ]; then
    C_B=$'\033[1;34m'; C_Y=$'\033[1;33m'; C_R=$'\033[1;31m'; C_0=$'\033[0m'
else
    C_B=""; C_Y=""; C_R=""; C_0=""
fi
log()  { printf '%s==>%s %s\n' "$C_B" "$C_0" "$*"; }
warn() { printf '%swarning:%s %s\n' "$C_Y" "$C_0" "$*" >&2; }
die()  { printf '%serror:%s %s\n' "$C_R" "$C_0" "$*" >&2; exit 1; }

print_help() {
    cat <<'HELP'
Install AE Agent Budget Dashboard (aetop).

Usage:
  curl -fsSL https://raw.githubusercontent.com/amplifiedengineer/aetop/main/install.sh | bash
  curl -fsSL .../install.sh | bash -s -- [flags]
  ./install.sh [flags]

What it does: downloads the aetop archive for this machine, checks it against
SHA256SUMS (and its build attestation when gh can), checks that the binary
reports the release version, and puts it in the bin folder. If the bin folder
is not on PATH, it prints the export line to add.

Env:
  AETOP_REF=<tag>              release to install, such as v1.2.3 (default: latest)
  AETOP_BIN_DIR=<dir>          bin folder (default: $HOME/.local/bin)
  AETOP_REQUIRE_ATTESTATION=1  abort unless the build attestation verifies

Flags:
  --ref <tag>      same as AETOP_REF
  -h, --help       show this help
HELP
}

while [ $# -gt 0 ]; do
    case "$1" in
        --ref) [ $# -ge 2 ] || die "--ref needs a tag"; REF="$2"; shift ;;
        --ref=*) REF="${1#--ref=}" ;;
        -h|--help) print_help; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
    shift
done

command -v curl >/dev/null 2>&1 || die "curl is required"
# shasum ships on macOS, sha256sum on Linux (a bare debian container has no shasum).
if command -v shasum >/dev/null 2>&1; then
    CKSUM_CMD=(shasum -a 256 -c)
elif command -v sha256sum >/dev/null 2>&1; then
    CKSUM_CMD=(sha256sum -c)
else
    die "shasum or sha256sum is required to verify the release archive"
fi

# Sets RESOLVED_TAG and RESOLVED_FROM_REF (1 when the tag is not a confirmed
# release: a branch or commit in AETOP_REF, or no release at all). Only a 404
# means "no release". Any other failure is fatal, since guessing picks the wrong
# release. The unauthenticated API allows 60 requests an hour, so a 403 is routine.
resolve_release() {
    if [ -n "$REF" ]; then
        # A tag-shaped ref (v1.2.3 or 1.2.3) pins that release. Releases are
        # tagged vX.Y.Z, so a ref without the v gets one.
        if printf '%s' "$REF" | grep -Eq '^v?[0-9]+\.[0-9]+\.[0-9]+$'; then
            RESOLVED_TAG="v${REF#v}"
            RESOLVED_FROM_REF=0
        else
            RESOLVED_TAG="$REF"
            RESOLVED_FROM_REF=1
        fi
        return
    fi
    local body code tag
    body="$(mktemp)"
    code="$(curl -sSL "${CURL_SAFE[@]}" --max-time "$API_MAX_TIME_SECS" -o "$body" -w '%{http_code}' "$API_BASE/releases/latest" 2>/dev/null)" || code="000"
    tag="$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$body" 2>/dev/null | head -n 1)"
    rm -f "$body"
    case "$code" in
        200)
            [ -n "$tag" ] || die "the release API returned 200 with no tag_name; refusing to guess a version"
            RESOLVED_TAG="$tag"; RESOLVED_FROM_REF=0 ;;
        404) RESOLVED_TAG=""; RESOLVED_FROM_REF=1 ;;
        *) die "could not read the release API (HTTP $code); retry, or pin a version with AETOP_REF=vX.Y.Z" ;;
    esac
}

# The one download seam.
_fetch() {
    curl -fsSL "${CURL_SAFE[@]}" --max-time "$DOWNLOAD_MAX_TIME_SECS" "$1" -o "$2"
}

# Sets TARGET to this machine's release target. macOS reports arm64, never
# aarch64.
release_target() {
    local version="$1" os arch
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os-$arch" in
        Darwin-arm64)  TARGET="aarch64-apple-darwin" ;;
        Darwin-x86_64) die "unsupported platform: Intel Macs have no release binary" ;;
        Linux-aarch64) TARGET="aarch64-unknown-linux-musl" ;;
        Linux-x86_64)  TARGET="x86_64-unknown-linux-musl" ;;
        *) die "unsupported platform: $os $arch" ;;
    esac
}

# Checks the build attestation of file $1 against the $RESOLVED_TAG tag. Without
# a gh that has `attestation`, it warns and goes on, unless
# AETOP_REQUIRE_ATTESTATION=1. A release with no attestation always fails.
verify_attestation() {
    local file="$1" name="${1##*/}" strict="${AETOP_REQUIRE_ATTESTATION:-0}" err
    if ! { command -v gh >/dev/null 2>&1 && gh attestation --help >/dev/null 2>&1; }; then
        [ "$strict" = "1" ] && die "AETOP_REQUIRE_ATTESTATION=1 but gh with 'attestation' support is not available"
        warn "checksum only, provenance not verified: install gh to check the build attestation"
        return 0
    fi
    if err="$(gh attestation verify "$file" --repo "$RELEASE_REPO" \
        --signer-workflow "$RELEASE_REPO/.github/workflows/release.yml" \
        --source-ref "refs/tags/$RESOLVED_TAG" 2>&1)"; then
        log "Verified the build attestation for $name"
        return 0
    fi
    # gh can wrap this text in a fetch error, so check it before the lenient
    # pattern below. A missing attestation is a refusal, whatever the strict flag.
    if printf '%s' "$err" | grep -qi 'no attestations found'; then
        die "no build attestation was found for $name on the $RESOLVED_TAG release, so the install is refused whether or not AETOP_REQUIRE_ATTESTATION is set, and there is no override. If this repository is private, run 'gh auth login' with an account that can see its attestations; otherwise install a release that has one."
    fi
    # A gh that is not logged in is a gap, not a mismatch.
    if [ "$strict" != "1" ] && printf '%s' "$err" | grep -qiE 'failed to fetch|gh auth login|GH_TOKEN|HTTP 401'; then
        warn "checksum only, provenance not verified: $(printf '%s' "$err" | head -n 1)"
        return 0
    fi
    die "attestation verification failed for $name: $err"
}

# Refuses when RESOLVED_FROM_REF says there is no release.
require_release() {
    [ "$RESOLVED_FROM_REF" -eq 0 ] && return 0
    if [ -n "$REF" ]; then
        die "AETOP_REF=$REF pins a branch or commit, not a published release; no release archive exists for it. Unset AETOP_REF to install the latest release."
    fi
    die "$RELEASE_REPO has published no release; a verified release archive cannot be fetched."
}

# Downloads asset $1 and SHA256SUMS of $RESOLVED_TAG into $STAGE, checks the
# asset's one line in SHA256SUMS, then its attestation. Nothing is run or
# unpacked before this passes.
fetch_verified() {
    local asset="$1"
    _fetch "$DOWNLOAD_BASE/$RESOLVED_TAG/$asset" "$STAGE/$asset" \
        || die "could not download $asset from the $RESOLVED_TAG release"
    # SHA256SUMS is unsigned (TLS and github.com only). The attestation is the proof.
    _fetch "$DOWNLOAD_BASE/$RESOLVED_TAG/$SUMS_NAME" "$STAGE/$SUMS_NAME" \
        || die "could not download $SUMS_NAME from the $RESOLVED_TAG release"
    # Filter to our line first: the check fails on a file that lists other assets.
    (cd "$STAGE" && grep -E "^[0-9a-f]{64}  ${asset}\$" "$SUMS_NAME" > "$asset.sha256") \
        || die "no checksum line for $asset in $SUMS_NAME; the release may be incomplete or corrupt"
    (cd "$STAGE" && "${CKSUM_CMD[@]}" "$asset.sha256") >/dev/null 2>&1 \
        || die "checksum mismatch for $asset; the download is corrupt"
    verify_attestation "$STAGE/$asset"
}

# Fails unless the binary $1 runs and reports version $2. A checksum proves the
# bytes arrived intact, not that they run or belong to this tag.
check_version() {
    local out
    out="$("$1" --version 2>/dev/null || true)"
    [ "$out" = "$BIN_NAME $2" ] \
        || die "version mismatch: the downloaded ${1##*/} reports '$out', expected '$BIN_NAME $2'"
}

install_aetop() {
    require_release
    local version="${RESOLVED_TAG#v}" asset
    release_target "$version"
    asset="${BIN_NAME}-${version}-${TARGET}.tar.gz"
    log "Installing AE Agent Budget Dashboard (aetop) from release $RESOLVED_TAG"
    STAGE="$(mktemp -d)"
    fetch_verified "$asset"
    tar -xzf "$STAGE/$asset" -C "$STAGE" "$BIN_NAME" 2>/dev/null \
        || die "$asset holds no $BIN_NAME; the $RESOLVED_TAG release may be corrupt"
    [ -f "$STAGE/$BIN_NAME" ] && [ ! -L "$STAGE/$BIN_NAME" ] \
        || die "$BIN_NAME in $asset is not a regular file"
    chmod 0755 "$STAGE/$BIN_NAME"
    check_version "$STAGE/$BIN_NAME" "$version"
    mkdir -p "$AETOP_BIN_DIR"
    BIN_TMP="$(mktemp "$AETOP_BIN_DIR/.$BIN_NAME.XXXXXX")"
    cp "$STAGE/$BIN_NAME" "$BIN_TMP"
    chmod 0755 "$BIN_TMP"
    mv -f "$BIN_TMP" "$AETOP_BIN_DIR/$BIN_NAME"
    log "Installed AE Agent Budget Dashboard (aetop) $version to $AETOP_BIN_DIR/$BIN_NAME"
    case ":$PATH:" in
        *":$AETOP_BIN_DIR:"*) ;;
        *) log "$AETOP_BIN_DIR is not on PATH; add this line to your shell start-up file: export PATH=\"$AETOP_BIN_DIR:\$PATH\"" ;;
    esac
    log "Done. Run aetop to open AE Agent Budget Dashboard."
}

# STAGE holds the download and BIN_TMP the half-installed binary. Both are
# removed on any exit, including an interrupt.
cleanup() {
    if [ -n "$STAGE" ]; then rm -rf "$STAGE"; fi
    if [ -n "$BIN_TMP" ]; then rm -f "$BIN_TMP"; fi
    return 0
}
# Tests set AETOP_INSTALL_SOURCE_ONLY to load the functions without installing.
if [ -z "${AETOP_INSTALL_SOURCE_ONLY:-}" ]; then
    trap cleanup EXIT
    trap 'exit 1' INT TERM
    resolve_release
    install_aetop
fi
