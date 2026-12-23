#!/usr/bin/env node
// Runs the test suite on a machine without a GPU (a cloud agent, a headless box).
//
//   node scripts/no-gpu-tests.mjs [--shard 1/2] [extra cargo test arguments]
//
// `--shard 1/2` runs the first half of the test programs, for two machines to share the work.
// The first shard also runs the unit tests, builds the examples and runs the doc tests.
//
// It runs `cargo test --workspace` with every static feature (excluding `dynamic-linking` so
// `#[global_allocator]` tests count engine allocations) and VOIDLITH_NO_GPU set, so
// `Gpu::headless` fails at once with a fixed message (`NO_GPU` in crates/voidlith-gfx/src/gpu.rs).
// A test whose failure carries that message needed a GPU and counts as skipped; every other
// failure, a build error or a crashed test binary fails the run. On a machine with a GPU,
// `scripts/check.mjs` runs every test.

import { execFileSync, spawn } from "node:child_process";

const NO_GPU = "VOIDLITH_NO_GPU is set: no GPU device is made";

const STATIC_WORKSPACE_FEATURES = "voidlith/gfx-precompiled-spirv,voidlith-sim/shader-prep-embedded,voidlith-cli/lua";
const extra = process.argv.slice(2);
const shardAt = extra.indexOf("--shard");
const shard = shardAt >= 0 ? extra.splice(shardAt, 2)[1] : null;
if (shardAt >= 0 && !/^([1-9]\d*)\/([1-9]\d*)$/.test(shard ?? "")) {
  console.log("no-gpu-tests: --shard takes a number and a count, such as 1/2");
  process.exit(1);
}
// Cargo refuses a feature of a package that the run leaves out.
const excluded = extra.filter((_, i) => extra[i - 1] === "--exclude");
const features = STATIC_WORKSPACE_FEATURES.split(",").filter((f) => !excluded.includes(f.split("/")[0])).join(",");
/** The cargo target choices to run, one `cargo test` each. */
function targets() {
  if (!shard) return [[]];
  const [index, count] = shard.split("/").map(Number);
  if (index > count) {
    console.log(`no-gpu-tests: there is no shard ${shard}`);
    process.exit(1);
  }
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
  const names = metadata.packages
    .filter((p) => !excluded.includes(p.name))
    .flatMap((p) => p.targets.filter((t) => t.kind.includes("test")).map((t) => t.name));
  // `--test` picks a name in every package, so a name counts once.
  const mine = [...new Set(names)].sort().filter((_, i) => i % count === index - 1).flatMap((name) => ["--test", name]);
  return index === 1 ? [["--lib", "--bins", "--examples", ...mine], ["--doc"]] : [mine];
}
let out = "";
let code = 0;
for (const chosen of targets()) {
  const args = ["test", "--workspace", "--features", features, "--no-fail-fast", ...chosen, ...extra];
  const child = spawn("cargo", args, { env: { ...process.env, VOIDLITH_NO_GPU: "1" }, stdio: ["ignore", "pipe", "pipe"] });
  for (const stream of [child.stdout, child.stderr]) {
    stream.on("data", (chunk) => {
      out += chunk;
      process.stdout.write(chunk);
    });
  }
  code = (await new Promise((resolve) => child.on("close", resolve))) || code;
}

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
