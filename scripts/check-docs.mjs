#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0
//
// Checks that every relative link and anchor in the repository docs resolves.
// It reads files only and makes no network request. Usage:
//   node scripts/check-docs.mjs [repo-root]
// Checked: README.md, SECURITY.md, docs/**/*.md and crates/*/README.md.
// Links with a scheme (https:, mailto:) are skipped.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

const root = resolve(process.argv[2] ?? ".");

function markdownIn(dir) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return markdownIn(path);
    return path.endsWith(".md") ? [path] : [];
  });
}

const crates = existsSync(join(root, "crates")) ? readdirSync(join(root, "crates")) : [];
const files = [
  join(root, "README.md"),
  join(root, "SECURITY.md"),
  ...markdownIn(join(root, "docs")),
  ...crates.map((c) => join(root, "crates", c, "README.md")),
].filter(existsSync);

// GitHub's heading slug: lowercase, drop punctuation, spaces to hyphens.
function slug(heading) {
  return heading
    .toLowerCase()
    .replace(/`/g, "")
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .trim()
    .replace(/\s+/g, "-");
}

// Text outside fenced code blocks and inline code, which can hold link-like text.
function prose(text) {
  let fenced = false;
  return text
    .split("\n")
    .map((line) => {
      if (line.trimStart().startsWith("```")) {
        fenced = !fenced;
        return "";
      }
      return fenced ? "" : line.replace(/`[^`]*`/g, "");
    })
    .join("\n");
}

const anchorCache = new Map();
function anchorsOf(file) {
  if (!anchorCache.has(file)) {
    const seen = new Map();
    const anchors = new Set();
    for (const line of prose(readFileSync(file, "utf8")).split("\n")) {
      const match = /^#{1,6}\s+(.*?)\s*#*$/.exec(line);
      if (!match) continue;
      const base = slug(match[1]);
      const count = seen.get(base) ?? 0;
      seen.set(base, count + 1);
      anchors.add(count === 0 ? base : `${base}-${count}`);
    }
    anchorCache.set(file, anchors);
  }
  return anchorCache.get(file);
}

const failures = [];
const linkPattern = /!?\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g;

for (const file of files) {
  const text = prose(readFileSync(file, "utf8"));
  for (const match of text.matchAll(linkPattern)) {
    const target = match[1].replace(/^<|>$/g, "");
    if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue;
    const [pathPart, anchor] = target.split("#");
    const destination = pathPart === "" ? file : resolve(dirname(file), pathPart);
    const where = `${relative(root, file)}: ${target}`;
    if (!existsSync(destination)) {
      failures.push(`${where} (no such file)`);
    } else if (anchor && destination.endsWith(".md") && !anchorsOf(destination).has(anchor)) {
      failures.push(`${where} (no such heading)`);
    }
  }
}

if (failures.length > 0) {
  console.error(`${failures.length} broken link(s):\n${failures.join("\n")}`);
  process.exit(1);
}
console.log(`checked ${files.length} files, all relative links resolve`);
