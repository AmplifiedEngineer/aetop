// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

// Runs verify_attestation from install.sh against a stub gh. PATH holds only a
// scratch folder, so a real gh on the developer machine can never leak in.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, readFileSync, symlinkSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const INSTALL_SH = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'install.sh');
const TAG = 'v1.2.3';
const SOURCE_REF_FLAG = '--source-ref';
const EXPECTED_SOURCE_REF = `refs/tags/${TAG}`;
const NO_ATTESTATIONS = 'no attestations found for subject';
const SYSTEM_TOOLS = ['bash', 'grep', 'head'];
const STUB_SHEBANG = '#!/bin/sh\n';

function realPath(tool) {
  return execFileSync('sh', ['-c', `command -v ${tool}`], { encoding: 'utf8' }).trim();
}

function writeExecutable(path, body) {
  writeFileSync(path, STUB_SHEBANG + body);
  chmodSync(path, 0o755);
}

// Returns the scratch folders; gh is only created when ghBody is given.
function scratch(ghBody) {
  const root = mkdtempSync(join(tmpdir(), 'aetop-install-'));
  const bin = join(root, 'bin');
  execFileSync('mkdir', [bin]);
  for (const tool of SYSTEM_TOOLS) symlinkSync(realPath(tool), join(bin, tool));
  // install.sh checks for these two on load; verify_attestation never runs them.
  writeExecutable(join(bin, 'curl'), 'exit 0\n');
  writeExecutable(join(bin, 'shasum'), 'exit 0\n');
  const argsFile = join(root, 'gh-args');
  if (ghBody !== undefined) {
    writeExecutable(
      join(bin, 'gh'),
      `if [ "$2" = "--help" ]; then exit 0; fi\nprintf '%s\\n' "$@" > '${argsFile}'\n${ghBody}\n`,
    );
  }
  return { root, bin, argsFile };
}

function runVerify(ghBody, extraEnv = {}) {
  const { root, bin, argsFile } = scratch(ghBody);
  const artifact = join(root, 'aetop.tar.gz');
  writeFileSync(artifact, 'x');
  const result = spawnSync(
    bin + '/bash',
    ['-c', `. '${INSTALL_SH}'; RESOLVED_TAG='${TAG}'; verify_attestation '${artifact}'`],
    {
      env: { PATH: bin, HOME: root, AETOP_INSTALL_SOURCE_ONLY: '1', ...extraEnv },
      encoding: 'utf8',
    },
  );
  const args = existsSync(argsFile) ? readFileSync(argsFile, 'utf8').split('\n') : [];
  return { ...result, args };
}

test('no gh on PATH warns that only the checksum was checked and succeeds', () => {
  // Arrange: no gh stub
  // Act
  const result = runVerify(undefined);
  // Assert
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /checksum only/);
});

test('gh reporting no attestations found fails', () => {
  // Arrange
  const gh = `printf '%s\\n' '${NO_ATTESTATIONS}' >&2\nexit 1`;
  // Act
  const result = runVerify(gh);
  // Assert
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /AETOP_REQUIRE_ATTESTATION/);
});

test('no attestations found wrapped in a failed to fetch message still fails', () => {
  // Arrange
  const gh = `printf '%s\\n' 'failed to fetch attestations: ${NO_ATTESTATIONS}' >&2\nexit 1`;
  // Act
  const result = runVerify(gh);
  // Assert
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /no build attestation was found/);
});

test('gh failing with only failed to fetch warns and succeeds', () => {
  // Arrange
  const gh = `printf '%s\\n' 'failed to fetch attestations' >&2\nexit 1`;
  // Act
  const result = runVerify(gh);
  // Assert
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /checksum only/);
});

test('AETOP_REQUIRE_ATTESTATION=1 with no gh fails', () => {
  // Arrange: no gh stub
  // Act
  const result = runVerify(undefined, { AETOP_REQUIRE_ATTESTATION: '1' });
  // Assert
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /AETOP_REQUIRE_ATTESTATION=1/);
});

test('a passing gh receives the release tag as the source ref', () => {
  // Arrange
  const gh = 'exit 0';
  // Act
  const result = runVerify(gh);
  // Assert
  assert.equal(result.status, 0, result.stderr);
  const at = result.args.indexOf(SOURCE_REF_FLAG);
  assert.notEqual(at, -1, `args: ${result.args.join(' ')}`);
  assert.equal(result.args[at + 1], EXPECTED_SOURCE_REF);
});

const TARGET_BY_PLATFORM = [
  ['Darwin', 'arm64', 'aarch64-apple-darwin'],
  ['Darwin', 'x86_64', 'x86_64-apple-darwin'],
  ['Linux', 'aarch64', 'aarch64-unknown-linux-musl'],
  ['Linux', 'x86_64', 'x86_64-unknown-linux-musl'],
];

for (const [os, arch, target] of TARGET_BY_PLATFORM) {
  test(`${os} ${arch} installs the ${target} archive`, () => {
    // Arrange: a uname that reports this platform
    const { root, bin } = scratch(undefined);
    writeExecutable(join(bin, 'uname'), `if [ "$1" = "-s" ]; then echo ${os}; else echo ${arch}; fi\n`);
    // Act
    const result = spawnSync(
      bin + '/bash',
      ['-c', `. '${INSTALL_SH}'; release_target 1.2.3; echo "$TARGET"`],
      { env: { PATH: bin, HOME: root, AETOP_INSTALL_SOURCE_ONLY: '1' }, encoding: 'utf8' },
    );
    // Assert
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), target);
  });
}
