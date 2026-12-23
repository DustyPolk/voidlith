#!/usr/bin/env node
// Runs every test of the workspace, several test programs at a time. `cargo test` runs them one
// after another, which leaves most of the machine idle.
//
//   node scripts/run-tests.mjs [--jobs N] [cargo options, such as --features a,b]
//
// Up to four programs run at once, each with four test threads unless RUST_TEST_THREADS says
// otherwise. TEST_JOBS=N is the same as --jobs N, for a run started by scripts/check.mjs.
//
// Cargo builds them all first. Each program then runs as `cargo test` would run it: in its
// package's folder, with its package's folder in CARGO_MANIFEST_DIR.
// The slowest (`FIRST`) start first, so that none is left running by itself at the end. The doc
// tests run last. The output of a program that fails is printed whole; the exit code is 1 if
// any failed.

import { spawn, spawnSync } from "node:child_process";
import { dirname } from "node:path";
import { availableParallelism } from "node:os";

/** The slowest test programs, slowest first. */
const FIRST = ["package_cli", "hourglass", "hourglass_skeleton", "showcase", "new_cli", "hourglass_clifftop", "hourglass_caverns", "game", "hourglass_shaft"];

const args = process.argv.slice(2);
const at = args.indexOf("--jobs");
const jobs = at >= 0 ? Number(args.splice(at, 2)[1]) : Number(process.env.TEST_JOBS) || Math.max(1, Math.min(4, Math.floor(availableParallelism() / 4)));

const build = spawnSync("cargo", ["test", "--workspace", "--no-run", "--message-format=json-render-diagnostics", ...args], {
  encoding: "utf8",
  stdio: ["ignore", "pipe", "inherit"],
  maxBuffer: 256 * 1024 * 1024,
});
if (build.status !== 0) process.exit(1);
const programs = build.stdout
  .split("\n")
  .filter((l) => l.startsWith("{"))
  .map((l) => JSON.parse(l))
  .filter((m) => m.reason === "compiler-artifact" && m.executable && m.profile.test)
  .map((m) => ({ name: `${dirname(m.manifest_path).split("/").pop()}/${m.target.name}`, target: m.target.name, exe: m.executable, cwd: dirname(m.manifest_path) }));

const failed = [];
let done = 0;
function run(p) {
  return new Promise((resolve) => {
    const start = Date.now();
    const child = spawn(p.exe, [], { cwd: p.cwd, env: { RUST_TEST_THREADS: "4", ...process.env, CARGO_MANIFEST_DIR: p.cwd } });
    let out = "";
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (out += d));
    child.on("error", (e) => (out += e));
    child.on("close", (code) => {
      const seconds = ((Date.now() - start) / 1000).toFixed(1);
      console.log(`[${++done}/${programs.length}] ${code === 0 ? "ok    " : "FAILED"} ${p.name} (${seconds} s)`);
      if (code !== 0) {
        failed.push(p.name);
        console.log(out);
      }
      resolve();
    });
  });
}
const place = (p) => (FIRST.includes(p.target) ? FIRST.indexOf(p.target) : FIRST.length);
const waiting = programs.toSorted((a, b) => place(a) - place(b));
await Promise.all(Array.from({ length: jobs }, async () => {
  while (waiting.length) await run(waiting.shift());
}));

if (spawnSync("cargo", ["test", "--workspace", "--doc", "--quiet", ...args], { stdio: "inherit" }).status !== 0) failed.push("doc tests");
if (failed.length) {
  console.log(`\nfailed: ${failed.join(", ")}`);
  process.exit(1);
}
console.log(`\nevery test passed (${programs.length} programs and the doc tests)`);
