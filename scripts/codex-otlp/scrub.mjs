#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0
// Dev tool, not shipped. Copies a capture folder into the fixtures folder with
// private values replaced, or checks that none are left.
//   scrub.mjs <capture-dir> <fixtures-dir> [--account-id X] [--org-id Y] [--literal kind=value]...
//   scrub.mjs --check <fixtures-dir>
//
// Every replacement keeps the byte length of the original, so a protobuf body
// stays decodable, and one value always maps to one placeholder across files,
// so join keys stay joinable.
import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir, hostname, userInfo } from "node:os";
import { join } from "node:path";

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const EMAIL = /[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g;
const MIN_LITERAL = 4;

export function placeholder(label, n, length) {
  const base = `${label}${n}`;
  return base.length >= length ? base.slice(0, length) : base.padEnd(length, "_");
}

export function makeScrubber(literals) {
  const seen = new Map();
  const swap = (kind, label, value) => {
    const key = `${kind}:${kind === "uuid" ? value.toLowerCase() : value}`;
    if (!seen.has(key)) {
      const n = [...seen.keys()].filter((k) => k.startsWith(`${kind}:`)).length + 1;
      seen.set(key, placeholder(label, n, value.length));
    }
    return seen.get(key);
  };
  // Longest first, so a home path is replaced before the user name inside it.
  const ordered = [...literals].sort((a, b) => b.value.length - a.value.length);

  return function scrub(text) {
    let out = text;
    for (const { kind, label, value } of ordered) {
      out = out.split(value).join(swap(kind, label, value));
    }
    out = out.replace(EMAIL, (m) => swap("email", "email-", m));
    out = out.replace(UUID, (m) => swap("uuid", "uuid-", m));
    return out;
  };
}

export function findLeaks(text) {
  return [...(text.match(UUID) ?? []), ...(text.match(EMAIL) ?? [])];
}

function ownLiterals(extra) {
  const list = [
    { kind: "home", label: "/home/user", value: homedir() },
    { kind: "host", label: "host-", value: hostname() },
    { kind: "host", label: "host-", value: hostname().split(".")[0] },
    { kind: "user", label: "user-", value: userInfo().username },
    ...extra,
  ];
  const kept = list.filter((l) => l.value.length >= MIN_LITERAL);
  for (const l of list) {
    if (l.value.length < MIN_LITERAL) console.error(`skipping ${l.kind} value shorter than ${MIN_LITERAL} characters`);
  }
  return kept;
}

function parseArgs(argv) {
  const positional = [];
  const extra = [];
  let check = false;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--check") check = true;
    else if (a === "--account-id") extra.push({ kind: "account", label: "account-", value: argv[++i] });
    else if (a === "--org-id") extra.push({ kind: "org", label: "org-", value: argv[++i] });
    else if (a === "--literal") {
      const [kind, ...rest] = argv[++i].split("=");
      extra.push({ kind, label: `${kind}-`, value: rest.join("=") });
    } else positional.push(a);
  }
  return { positional, extra, check };
}

const protocLines = (buf) => {
  const r = spawnSync("protoc", ["--decode_raw"], { input: buf });
  return r.status === 0 ? r.stdout.toString("latin1").split("\n").length : null;
};

function main() {
  const { positional, extra, check } = parseArgs(process.argv.slice(2));
  if (check) {
    const [dir] = positional;
    if (!dir) return usage();
    const bad = [];
    for (const name of readdirSync(dir).sort()) {
      const leaks = findLeaks(readFileSync(join(dir, name)).toString("latin1"));
      if (leaks.length) bad.push(`${name}: ${leaks.length} UUID or email value(s) remain`);
    }
    if (bad.length) {
      console.error(bad.join("\n"));
      return 1;
    }
    console.log("clean: no UUID or email found");
    return 0;
  }

  const [src, dest] = positional;
  if (!src || !dest) return usage();
  mkdirSync(dest, { recursive: true });
  const scrub = makeScrubber(ownLiterals(extra));
  let failed = false;
  for (const name of readdirSync(src).sort()) {
    const original = readFileSync(join(src, name));
    const cleaned = Buffer.from(scrub(original.toString("latin1")), "latin1");
    if (name.endsWith(".body") && !name.includes(".decoded.")) {
      const before = protocLines(original);
      if (before !== null && before !== protocLines(cleaned)) {
        console.error(`${name}: scrubbing broke the protobuf structure; add the value with --literal instead`);
        failed = true;
        continue;
      }
    }
    writeFileSync(join(dest, name), cleaned);
  }
  return failed ? 1 : 0;
}

function usage() {
  console.error("usage: scrub.mjs <capture-dir> <fixtures-dir> [--account-id X] [--org-id Y] [--literal kind=value]\n       scrub.mjs --check <fixtures-dir>");
  return 2;
}

if (import.meta.url === `file://${process.argv[1]}`) process.exit(main());
