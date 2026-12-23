#!/usr/bin/env node
// The checks a change passes before it is pushed. `.githooks/pre-push` runs this; run it by
// hand any time. GitHub Actions (.github/workflows/check.yml) runs it without a GPU on every pull
// request and on `main`, so the tests that need a GPU only run here.
//
//   node scripts/check.mjs            build, lean feature matrix, doc checks, every test
//                                     (needs a GPU)
//   node scripts/check.mjs --docs     only the doc checks
//   node scripts/check.mjs --part cli one part of the checks: builds, variants, cli or tests.
//                                     GitHub Actions runs them at once; together they are
//                                     every check
//   VOIDLITH_NO_GPU=1 node scripts/check.mjs --part tests --shard 1/2
//                                     half of the test programs (scripts/no-gpu-tests.mjs)
//   VOIDLITH_NO_GPU=1 node scripts/check.mjs
//                                     the same on a machine without a GPU: tests that need
//                                     one are skipped (scripts/no-gpu-tests.mjs)
//
// It stops at the first step that fails. `git push --no-verify` skips the hook.
//
// The lean feature matrix checks `voidlith-gfx` with `--no-default-features` under each
// shader mode and under each `gfx-*` pass feature on its own, with warnings denied. The
// `--all-features` build cannot see a pass that only compiles, or only stays warning-free,
// when another feature is on. The `gfx-*` list is read from Cargo metadata, so a new pass
// feature is checked without editing this file. The matrix builds in its own target
// directory (`<target>/feature-matrix`), so its `RUSTFLAGS` do not invalidate the main build.
// The matrix also checks the engine crate lean in the feature sets of `leanEngine` below, and
// runs `tests/foresight_off.rs` with every default feature but `foresight`: a game that
// commits must play the same with the film compiled out.

import { spawnSync } from "node:child_process";
import { execFileSync } from "node:child_process";
import { join } from "node:path";

const root = execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim();
const noGpu = Boolean(process.env.VOIDLITH_NO_GPU);

const GFX = "voidlith-gfx";
const SHADER_MODES = ["wgpu-wgsl", "gfx-precompiled-spirv"];
const metadata = JSON.parse(
  execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }),
);
const gfxFeatures = Object.keys(metadata.packages.find((p) => p.name === GFX).features);
const ENGINE = "voidlith";
const CLI = "voidlith-cli";
// Every static workspace feature enabled without `dynamic-linking`, so all `#[global_allocator]`
// allocation-counting tests genuinely observe allocations across engine crates.
const STATIC_WORKSPACE_FEATURES = "voidlith/gfx-precompiled-spirv,voidlith-sim/shader-prep-embedded,voidlith-cli/lua";
const defaultsWithoutForesight = metadata.packages.find((p) => p.name === ENGINE).features.default.filter((f) => f !== "foresight").join(",");
const passFeatures = gfxFeatures.filter((f) => f.startsWith("gfx-") && !SHADER_MODES.includes(f) && f !== "gfx-hot-reload").sort();
const matrixEnv = {
  ...process.env,
  CARGO_TARGET_DIR: join(process.env.CARGO_TARGET_DIR || join(root, "target"), "feature-matrix"),
  RUSTFLAGS: `${process.env.RUSTFLAGS ?? ""} -D warnings`.trim(),
};
const PARTS = ["builds", "variants", "cli", "tests"];
const partAt = process.argv.indexOf("--part");
const part = partAt >= 0 ? process.argv[partAt + 1] : null;
if (partAt >= 0 && !PARTS.includes(part)) {
  console.log(`check: --part takes one of ${PARTS.join(", ")}`);
  process.exit(1);
}
const shardAt = process.argv.indexOf("--shard");
const shard = shardAt >= 0 ? process.argv.slice(shardAt, shardAt + 2) : [];
if (shardAt >= 0 && (part !== "tests" || !noGpu)) {
  console.log("check: --shard needs --part tests and VOIDLITH_NO_GPU=1");
  process.exit(1);
}
const lean = (features) => [
  `${GFX} builds lean with ${features}`,
  "cargo",
  ["check", "--quiet", "-p", GFX, "--no-default-features", "--features", features],
  matrixEnv,
];
const leanEngine = (features) => [
  `${ENGINE} builds lean with ${features}`,
  "cargo",
  ["check", "--quiet", "-p", ENGINE, "--lib", "--no-default-features", "--features", features],
  matrixEnv,
];
const matrix = [
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11"),
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11,sim-world"),
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11,foresight"),
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11,foresight,debug-overlay,rewind"),
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11,foresight,debug-overlay"),
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11,foresight,rewind"),
  leanEngine("wgpu-vulkan,wgpu-wgsl,winit-x11,debug-overlay,rewind"),
  leanEngine("platform-desktop"),
  leanEngine("platform-headless"),
  leanEngine("game-2d"),
  leanEngine("game-2d,dynamic-linking"),
  [
    "dynamic-linking links and passes headless tests",
    "cargo",
    ["test", "--quiet", "-p", ENGINE, "--features", "dynamic-linking", "--test", "public_surface", "--test", "window_modes"],
    matrixEnv,
  ],
  [
    "a commit runs its action with Foresight compiled out",
    "cargo",
    ["test", "--quiet", "-p", ENGINE, "--no-default-features", "--features", defaultsWithoutForesight, "--test", "foresight_off"],
    matrixEnv,
  ],
  ...SHADER_MODES.map((mode) => lean(`wgpu-vulkan,${mode}`)),
  // `gfx-hot-reload` pulls in `wgpu-wgsl`, the shader mode a lean development build uses.
  ...passFeatures.map((f) => lean(`wgpu-vulkan,gfx-hot-reload,${f}`)),
  [`${CLI} builds clean with default features`, "cargo", ["check", "--quiet", "-p", CLI, "--all-targets"], matrixEnv],
  [`${CLI} builds clean with lua feature`, "cargo", ["check", "--quiet", "-p", CLI, "--all-targets", "--features", "lua"], matrixEnv],
  [`${CLI} passes tests with default features`, "cargo", ["test", "--quiet", "-p", CLI], matrixEnv],
  // In parts, the CLI's tests with `lua` move here from the test suite: they build a whole game,
  // which the step above has just built.
  ...(part ? [[`${CLI} passes tests with lua feature`, "cargo", ["test", "--quiet", "-p", CLI, "--features", "lua"], matrixEnv]] : []),
];

const steps = [
  ["every target builds", "cargo", ["check", "--workspace", "--all-targets", "--all-features"]],
  ...matrix,
  [
    "voidlith-sim and voidlith-cli stay free of GPU, window, audio and Lua crates",
    "sh",
    // The CLI's optional `lua` feature pulls in mlua on purpose, so it is checked with its defaults.
    ["-c", "! { cargo tree -q -p voidlith-sim -e normal --all-features --prefix none; cargo tree -q -p voidlith-cli -e normal --prefix none; } | grep -E '^(wgpu|winit|cpal|gilrs|mlua) '"],
  ],
  ["doc comments name existing code", "node", ["scripts/doc-refs.mjs"]],
  [
    "the rolling checkpoint model holds in every reachable state",
    "sh",
    // TLC is `tla2tools.jar`: set TLA2TOOLS to it, or install it with mise as `http:tla2tools`.
    ["-c", 'jar="${TLA2TOOLS:-$(mise where http:tla2tools 2>/dev/null)/tla2tools.jar}"; [ -f "$jar" ] || { echo "tla2tools.jar not found: set TLA2TOOLS"; exit 1; }; cd scripts/models && java -XX:+UseParallelGC -cp "$jar" tlc2.TLC -workers auto -metadir "$root/target/tlc" -config RollingCheckpoints.cfg RollingCheckpoints.tla'],
    { ...process.env, root },
  ],
  noGpu
    ? ["tests that need no GPU", "node", ["scripts/no-gpu-tests.mjs", ...shard, ...(part ? ["--exclude", CLI] : [])]]
    : ["every test", "node", ["scripts/run-tests.mjs", ...(part ? ["--exclude", CLI, "--features", STATIC_WORKSPACE_FEATURES.replace(`,${CLI}/lua`, "")] : ["--features", STATIC_WORKSPACE_FEATURES])]],
];
// The part a step belongs to: the test suite, the CLI's own steps, the engine's tests under other
// features, and `builds` for the rest, so a new step is always in exactly one part.
const partOf = ([, , args]) => {
  if (/^scripts\/(run|no-gpu)-tests\.mjs$/.test(args[0])) return "tests";
  if (args.includes(CLI)) return "cli";
  return args[0] === "test" ? "variants" : "builds";
};
const docsOnly = process.argv.includes("--docs");
const chosen = docsOnly ? steps.filter((s) => s[2][0] === "scripts/doc-refs.mjs") : part ? steps.filter((s) => partOf(s) === part) : steps;
for (const [what, cmd, args, env] of chosen) {
  console.log(`\ncheck: ${what} (${cmd} ${args.join(" ")})`);
  const r = spawnSync(cmd, args, { cwd: root, stdio: "inherit", env: env ?? process.env });
  if (r.status !== 0) {
    console.log(`\ncheck: FAILED at "${what}". Fix it, or push with --no-verify to skip the checks.`);
    process.exit(1);
  }
}
console.log(part ? `\ncheck: all of ${part} passed` : "\ncheck: all passed");
