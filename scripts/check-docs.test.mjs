// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import assert from "node:assert/strict";

const script = join(dirname(fileURLToPath(import.meta.url)), "check-docs.mjs");

function check(files) {
  const root = mkdtempSync(join(tmpdir(), "check-docs-"));
  mkdirSync(join(root, "docs"));
  for (const [name, text] of Object.entries(files)) writeFileSync(join(root, name), text);
  return spawnSync("node", [script, root], { encoding: "utf8" });
}

test("accepts links to files and headings", () => {
  // Arrange
  const files = {
    "README.md": "# Top\n\n[a](docs/a.md#the-heading) [self](#top) [web](https://example.com/x)\n",
    "docs/a.md": "# A\n\n## The heading\n",
  };
  // Act
  const result = check(files);
  // Assert
  assert.equal(result.status, 0, result.stderr);
});

test("reports a missing file", () => {
  // Arrange
  const files = { "README.md": "[a](docs/missing.md)\n" };
  // Act
  const result = check(files);
  // Assert
  assert.equal(result.status, 1);
  assert.match(result.stderr, /README\.md: docs\/missing\.md \(no such file\)/);
});

test("reports a missing heading", () => {
  // Arrange
  const files = { "README.md": "[a](docs/a.md#nope)\n", "docs/a.md": "# A\n" };
  // Act
  const result = check(files);
  // Assert
  assert.equal(result.status, 1);
  assert.match(result.stderr, /no such heading/);
});

test("ignores link text inside code", () => {
  // Arrange
  const files = { "README.md": "Use `[a](nope.md)` like this:\n\n```\n[b](nope.md)\n```\n" };
  // Act
  const result = check(files);
  // Assert
  assert.equal(result.status, 0, result.stderr);
});
