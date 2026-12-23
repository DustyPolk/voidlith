#!/usr/bin/env node
// Finds names in docs that the code no longer has.
//
//   node scripts/doc-refs.mjs          list dangling references; exit 1 if there are any
//                                      (.githooks/pre-commit runs it)
//
// A reference is a backticked `Type::name`, also behind a module path (`film::Shot::Off`), or a
// backticked repository path (`crates/voidlith-sim/src/actors.rs`) that must exist,
// in a doc comment (`///`, `//!`) under src/ or crates/*/src/, anywhere in SPEC.md, or
// anywhere in skills/**/*.md. It dangles when the workspace defines `Type` (a struct, enum
// or trait) but nothing named `name` belongs to it: no method or associated item in an
// `impl` of it, no field, no variant. A rename or a move that leaves the old name in docs
// or portable skills is caught here.
//
// A name that is meant to stay (a design sketch, a type a game defines) goes in
// scripts/doc-refs-allow.txt, one `Type::name` a line, with a `#` reason after it.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

function rustFiles(dir) {
  if (!existsSync(dir)) return [];
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...rustFiles(path));
    else if (name.endsWith(".rs")) out.push(path);
  }
  return out;
}

function markdownFiles(dir) {
  if (!existsSync(dir)) return [];
  const out = [];
  for (const name of readdirSync(dir).sort()) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...markdownFiles(path));
    else if (name.endsWith(".md")) out.push(path);
  }
  return out;
}

function workspaceRustFiles(root) {
  const dirs = [join(root, "src")];
  const cratesDir = join(root, "crates");
  if (existsSync(cratesDir)) {
    for (const name of readdirSync(cratesDir)) {
      const src = join(cratesDir, name, "src");
      if (existsSync(src) && statSync(src).isDirectory()) dirs.push(src);
    }
  }
  return dirs.flatMap(rustFiles);
}

// Blanks comments, strings and char literals (keeping newlines) so braces inside them do
// not throw off the block matching.
function code(text) {
  return text.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\/|r#*"[\s\S]*?"#*|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\\n])'/g, (m) => m.replace(/[^\n]/g, " "));
}

function blockAt(text, from) {
  const open = text.indexOf("{", from);
  if (open < 0) return "";
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}" && --depth === 0) return text.slice(open, i + 1);
  }
  return text.slice(open);
}

// Items at the top level of a block: nested blocks (fn bodies) are dropped.
function topLevel(block) {
  let depth = 0;
  let out = "";
  for (const ch of block.slice(1, -1)) {
    if (ch === "{") depth++;
    if (depth === 0) out += ch;
    if (ch === "}") depth--;
  }
  return out;
}

export function danglingRefs(root) {
  const files = workspaceRustFiles(root).map((path) => ({ path, text: readFileSync(path, "utf8") }));
  const defined = new Set();
  const members = new Map();
  const add = (ty, names) => {
    if (!members.has(ty)) members.set(ty, new Set());
    for (const n of names) members.get(ty).add(n);
  };
  for (const { text } of files) {
    const src = code(text);
    for (const m of src.matchAll(/\b(struct|enum|trait|union)\s+([A-Z]\w*)/g)) {
      const ty = m[2];
      defined.add(ty);
      const brace = src.indexOf("{", m.index);
      const semi = src.indexOf(";", m.index);
      if (brace < 0 || (semi >= 0 && semi < brace)) continue; // tuple or unit struct
      const body = topLevel(blockAt(src, m.index));
      add(ty, [...body.matchAll(/(?:^|[,{]|\n)\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?([A-Za-z_]\w*)\s*[:,({]/g)].map((x) => x[1]));
      add(ty, [...body.matchAll(/\bfn\s+(\w+)|\b(?:const|type)\s+([A-Za-z_]\w*)\s*[:=<]/g)].map((x) => x[1] ?? x[2]));
      add(ty, [...body.matchAll(/^\s*([A-Z]\w*)\b/gm)].map((x) => x[1]));
    }
    for (const m of src.matchAll(/\bimpl\b(?:\s*<[^{;]*?>)?\s+(?:[\w:]+(?:<[^{;]*?>)?\s+for\s+)?(?:[\w]+::)*([A-Z]\w*)[^{;]*\{/g)) {
      const body = topLevel(blockAt(src, m.index));
      add(m[1], [...body.matchAll(/\bfn\s+(\w+)|\b(?:const|type)\s+([A-Za-z_]\w*)\s*[:=<]/g)].map((x) => x[1] ?? x[2]));
    }
  }

  const allowed = new Set();
  try {
    for (const line of readFileSync(join(root, "scripts/doc-refs-allow.txt"), "utf8").split("\n")) {
      const name = line.replace(/#.*/, "").trim();
      if (name) allowed.add(name);
    }
  } catch {
    // no allow list
  }

  const found = [];
  const scan = (file, text, docOnly) => {
    text.split("\n").forEach((line, i) => {
      if (docOnly && !/^\s*\/\/[\/!]/.test(line)) return;
      for (const m of line.matchAll(/`(?:[a-z_]\w*::)*([A-Z]\w*)::([A-Za-z_]\w*)/g)) {
        const [, ty, item] = m;
        const name = `${ty}::${item}`;
        if (defined.has(ty) && !members.get(ty)?.has(item) && !allowed.has(name)) found.push({ file, line: i + 1, name });
      }
      for (const m of line.matchAll(PATH)) {
        const path = m[1].replace(/[:#].*$/, "");
        if (!existsSync(join(root, path)) && !allowed.has(path)) found.push({ file, line: i + 1, name: path });
      }
    });
  };
  for (const { path, text } of files) scan(relative(root, path), text, true);
  if (existsSync(join(root, "SPEC.md"))) scan("SPEC.md", readFileSync(join(root, "SPEC.md"), "utf8"), false);
  for (const path of markdownFiles(join(root, "skills"))) {
    scan(relative(root, path), readFileSync(path, "utf8"), false);
  }
  return found;
}

/** A backticked repository path: one of the source roots, then a file name with an extension. */
const PATH = /`((?:src|crates|tests|examples|scripts|shaders|assets|docs)\/[\w./-]*\.\w+(?::\d+)?)`/g;

function report(found) {
  return [
    `${found.length} doc reference${found.length === 1 ? "" : "s"} name${found.length === 1 ? "s" : ""} something the code no longer has:`,
    ...found.map((f) => `  ${f.file}:${f.line}  ${f.name}`),
    "Fix each to the current name or path, or add a deliberate one to scripts/doc-refs-allow.txt with a reason.",
  ].join("\n");
}

function main() {
  let root;
  try {
    root = execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
  } catch {
    console.error("doc-refs: not inside a git repository");
    process.exit(2);
  }
  const found = danglingRefs(root);
  if (found.length === 0) {
    console.log("Every `Type::name` in the doc comments, SPEC.md, and skills/ exists in the code.");
    return;
  }
  console.log(report(found));
  process.exit(1);
}

if (import.meta.url === `file://${process.argv[1]}`) main();
