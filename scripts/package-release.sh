#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Igor Santos
# SPDX-License-Identifier: Apache-2.0
#
# Writes the release archive of one target to dist/. The shared build workflow
# sets TARGET, VERSION, BIN_DIR and BIN.
set -euo pipefail

name="$BIN-$VERSION-$TARGET"
mkdir -p dist

if [[ "$TARGET" == *-windows-* ]]; then
  archive="$PWD/dist/$name.zip"
  (cd "$BIN_DIR" && 7z a -tzip "$archive" "$BIN.exe" >/dev/null)
  exit 0
fi

# bsdtar on macOS adds a ._name entry for a file with extended attributes,
# which the installer refuses.
export COPYFILE_DISABLE=1
flags=()
if [[ "$TARGET" == *-apple-* ]]; then flags=(--no-mac-metadata); fi
tar ${flags[@]+"${flags[@]}"} -czf "dist/$name.tar.gz" -C "$BIN_DIR" "$BIN"
if [[ "$(tar -tzf "dist/$name.tar.gz")" != "$BIN" ]]; then
  echo "::error::The archive does not hold $BIN alone." >&2
  exit 1
fi
