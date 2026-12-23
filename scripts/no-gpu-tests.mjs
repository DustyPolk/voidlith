#!/usr/bin/env node
// Runs the test suite on a machine without a GPU (a cloud agent, a headless box).
//
//   node scripts/no-gpu-tests.mjs [extra cargo test arguments]
//
// It runs `cargo test --workspace` with every static feature (excluding `dynamic-linking` so
// `#[global_allocator]` tests count engine allocations) and VOIDLITH_NO_GPU set, so
// `Gpu::headless` fails at once with a fixed message (`NO_GPU` in crates/voidlith-gfx/src/gpu.rs).
// A test whose failure carries that message needed a GPU and counts as skipped; every other
// failure, a build error or a crashed test binary fails the run. On a machine with a GPU,
// `scripts/check.mjs` runs every test.

import { spawn } from "node:child_process";

const NO_GPU = "VOIDLITH_NO_GPU is set: no GPU device is made";

const STATIC_WORKSPACE_FEATURES = "voidlith/gfx-precompiled-spirv,voidlith-sim/shader-prep-embedded,voidlith-cli/lua";
const extra = process.argv.slice(2);
// Cargo refuses a feature of a package that the run leaves out.
const excluded = extra.filter((_, i) => extra[i - 1] === "--exclude");
const features = STATIC_WORKSPACE_FEATURES.split(",").filter((f) => !excluded.includes(f.split("/")[0])).join(",");
const args = ["test", "--workspace", "--features", features, "--no-fail-fast", ...extra];
const child = spawn("cargo", args, { env: { ...process.env, VOIDLITH_NO_GPU: "1" }, stdio: ["ignore", "pipe", "pipe"] });
let out = "";
for (const stream of [child.stdout, child.stderr]) {
  stream.on("data", (chunk) => {
    out += chunk;
    process.stdout.write(chunk);
  });
}
const code = await new Promise((resolve) => child.on("close", resolve));

// Each failed test prints a section "---- <name> stdout ----" with its output and panic.
const sections = new Map();
let binary = "";
let current = null;
for (const line of out.split("\n")) {
  const running = line.match(/^\s*Running (?:unittests )?(\S+)/) || line.match(/^\s*Doc-tests (\S+)/);
  if (running) binary = running[1];
  const head = line.match(/^---- (.+) stdout ----$/);
  if (head) {
    current = `${binary} :: ${head[1]}`;
    sections.set(current, "");
    continue;
  }
  if (current !== null) {
    if (/^(failures:|successes:)$/.test(line.trim())) current = null;
    else sections.set(current, sections.get(current) + line + "\n");
  }
}

const skipped = [];
const failed = [];
for (const [name, text] of sections) (text.includes(NO_GPU) ? skipped : failed).push(name);

let passed = 0;
for (const m of out.matchAll(/^test result: \w+\. (\d+) passed; (\d+) failed/gm)) passed += Number(m[1]);

const broken = [];
if (/^error(\[E\d+\])?: /m.test(out) && /could not compile/.test(out)) broken.push("the build failed");
for (const m of out.matchAll(/process didn't exit successfully: .*\((signal: [^)]*)\)/g)) broken.push(`a test binary crashed (${m[1]})`);

console.log(`\nno-gpu-tests: ${passed} passed, ${skipped.length} skipped for want of a GPU, ${failed.length} failed`);
for (const name of failed) console.log(`  FAILED ${name}`);
for (const why of broken) console.log(`  BROKEN ${why}`);
if (failed.length || broken.length) process.exit(1);
if (code !== 0 && skipped.length === 0) {
  console.log(`  cargo exited with ${code} and no test failure explains it`);
  process.exit(1);
}
