#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0
// Dev tool, not shipped: records every OTLP/HTTP request Codex sends so the
// bodies can become test fixtures. Usage: capture-server.mjs <port> <out-dir>
import { createServer } from "node:http";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";

const [portArg, outDir] = process.argv.slice(2);
if (portArg === undefined || outDir === undefined) {
  console.error("usage: capture-server.mjs <port> <out-dir>");
  process.exit(2);
}
mkdirSync(outDir, { recursive: true });

const hasProtoc = spawnSync("protoc", ["--version"]).status === 0;
let seq = 0;

function redact(headers) {
  const out = { ...headers };
  for (const name of Object.keys(out)) {
    if (name.toLowerCase() === "authorization") out[name] = "REDACTED";
  }
  return out;
}

function save(req, rawBody) {
  const gzipped = String(req.headers["content-encoding"] ?? "").includes("gzip");
  // Fixtures hold the decompressed bytes, so the scrubber can edit them.
  const body = gzipped ? gunzipSync(rawBody) : rawBody;
  const contentType = String(req.headers["content-type"] ?? "");
  const isJson = contentType.includes("json");
  const stem = `${String(++seq).padStart(4, "0")}${req.url.replaceAll("/", "-")}`;
  const base = join(outDir, stem);

  writeFileSync(`${base}.request.json`, JSON.stringify({
    method: req.method,
    path: req.url,
    contentType,
    bodyDecompressed: gzipped,
    bodyBytes: body.length,
    headers: redact(req.headers),
  }, null, 2) + "\n");
  writeFileSync(`${base}.body`, body);

  if (isJson) {
    try {
      writeFileSync(`${base}.decoded.json`, JSON.stringify(JSON.parse(body.toString("utf8")), null, 2) + "\n");
    } catch (err) {
      console.error(`${stem}: body is not valid JSON (${err.message})`);
    }
  } else if (hasProtoc) {
    const decoded = spawnSync("protoc", ["--decode_raw"], { input: body });
    if (decoded.status === 0) writeFileSync(`${base}.decoded.txt`, decoded.stdout);
  }
  console.log(`${stem} ${contentType || "(no content type)"} ${body.length} bytes`);
}

const server = createServer((req, res) => {
  const chunks = [];
  req.on("data", (chunk) => chunks.push(chunk));
  req.on("end", () => {
    try {
      if (req.method === "POST") save(req, Buffer.concat(chunks));
    } catch (err) {
      console.error(`${req.url}: ${err.message}`);
    }
    res.writeHead(200, { "content-length": "0" });
    res.end();
  });
});

server.listen(Number(portArg), "127.0.0.1", () => {
  console.log(`listening on 127.0.0.1:${server.address().port}, writing to ${outDir}`);
});
process.on("SIGINT", () => server.close(() => process.exit(0)));
