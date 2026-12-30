// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { gzipSync } from "node:zlib";
import { findLeaks, makeScrubber } from "./scrub.mjs";

const here = import.meta.dirname;
const UUID_A = "019a1b2c-3d4e-7f50-8a9b-0c1d2e3f4a5b";
const UUID_B = "11111111-2222-4333-8444-555555555555";

async function withServer(fn) {
  const out = mkdtempSync(join(tmpdir(), "capture-"));
  const child = spawn(process.execPath, [join(here, "capture-server.mjs"), "0", out]);
  const port = await new Promise((resolve) => {
    child.stdout.on("data", (d) => {
      const m = /127\.0\.0\.1:(\d+)/.exec(String(d));
      if (m) resolve(Number(m[1]));
    });
  });
  try {
    await fn(port, out);
  } finally {
    child.kill("SIGINT");
  }
  return out;
}

const post = (port, path, body, headers) =>
  fetch(`http://127.0.0.1:${port}${path}`, { method: "POST", body, headers });

// field 1 = length-delimited string, as protobuf encodes a string attribute.
const pbString = (s) => Buffer.concat([Buffer.from([0x0a, s.length]), Buffer.from(s)]);

test("capture server answers 200 empty and records JSON and protobuf requests", async () => {
  // Arrange
  const json = JSON.stringify({ resourceLogs: [{ session: UUID_A }] });
  const proto = pbString(`user bob@example.com ${UUID_A}`);

  // Act
  const out = await withServer(async (port) => {
    const a = await post(port, "/v1/logs", json, { "content-type": "application/json", authorization: "Bearer secret" });
    const b = await post(port, "/v1/traces", gzipSync(proto), { "content-type": "application/x-protobuf", "content-encoding": "gzip" });
    // Assert
    assert.equal(a.status, 200);
    assert.equal(await a.text(), "");
    assert.equal(b.status, 200);
  });

  // Assert
  const files = readdirSync(out).sort();
  assert.ok(files.includes("0001-v1-logs.decoded.json"));
  const meta = JSON.parse(readFileSync(join(out, "0001-v1-logs.request.json"), "utf8"));
  assert.equal(meta.headers.authorization, "REDACTED");
  assert.equal(meta.contentType, "application/json");
  assert.deepEqual(readFileSync(join(out, "0002-v1-traces.body")), proto);
  assert.equal(JSON.parse(readFileSync(join(out, "0002-v1-traces.request.json"), "utf8")).bodyDecompressed, true);
});

test("scrubber keeps one placeholder per value and the byte length", () => {
  // Arrange
  const scrub = makeScrubber([{ kind: "home", label: "/home/user", value: homedir() }]);
  const text = `a=${UUID_A} b=${UUID_B} again=${UUID_A} mail=bob@example.com path=${homedir()}/x`;

  // Act
  const out = scrub(text);

  // Assert
  assert.equal(out.length, text.length);
  assert.deepEqual(findLeaks(out), []);
  const [first, , third] = [...out.matchAll(/uuid-\d+_*/g)].map((m) => m[0]);
  assert.equal(first, third);
  assert.ok(!out.includes(homedir()));
});

test("scrub CLI cleans a protobuf body and check mode flags leftovers", () => {
  // Arrange
  const src = mkdtempSync(join(tmpdir(), "src-"));
  const dest = mkdtempSync(join(tmpdir(), "dest-"));
  writeFileSync(join(src, "0001-v1-logs.body"), pbString(`${UUID_A} bob@example.com`));
  const scrubCli = join(here, "scrub.mjs");

  // Act
  const scrubbed = spawnSync(process.execPath, [scrubCli, src, dest]);
  const clean = spawnSync(process.execPath, [scrubCli, "--check", dest]);
  const dirty = spawnSync(process.execPath, [scrubCli, "--check", src]);

  // Assert
  assert.equal(scrubbed.status, 0, String(scrubbed.stderr));
  assert.equal(clean.status, 0);
  assert.equal(dirty.status, 1);
  assert.equal(readFileSync(join(dest, "0001-v1-logs.body")).length, readFileSync(join(src, "0001-v1-logs.body")).length);
});
