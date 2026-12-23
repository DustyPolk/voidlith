#!/usr/bin/env bash
# Builds an example for the web (SPEC.md section 3) with
# `voidlith web`: on WebGPU, with sound (Web Audio, started on the first key press),
# gamepads and Ogg files. An example that requires the `lua` feature is built with it,
# and that needs WASI_SDK_PATH set to an unpacked WASI SDK 34 (`voidlith web` names the
# download); the others are built without Lua and need no SDK.
#
#   scripts/build-web.sh [example]      # the example `demo` if none is named
#
# Writes target/web/<example>/: index.html, <example>.js, <example>_bg.wasm and
# assets.pack, which holds assets/. Serve that folder over http (a browser will not load a
# module from file://), for example
#   python3 -m http.server -d target/web/demo 8000
# and open http://localhost:8000 in a browser with WebGPU.
set -euo pipefail

example="${1:-demo}"
root="$(cd "$(dirname "$0")/.." && pwd)"
features=wgpu-webgpu,wgpu-wgsl,audio,gamepad,ogg,tiled,aseprite,tuning,save,clips,bugs,rewind,sim-world,sim-actors,sim-weather,gfx-gi,gfx-fluid,gfx-water,gfx-fog,gfx-volumetrics,gfx-trails,gfx-feedback,gfx-world-mirrors,gfx-custom-shaders,gfx-inspect,gfx-hot-reload,gfx-palette-regions,foresight
requires_lua='
    const targets = JSON.parse(require("fs").readFileSync(0, "utf8")).packages.flatMap((p) => p.targets);
    const example = targets.find((t) => t.kind.includes("example") && t.name === process.argv[1]);
    process.exit(example?.["required-features"]?.includes("lua") ? 0 : 1);'
if cargo metadata --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" | node -e "$requires_lua" "$example"; then
    features="lua,$features"
fi

cargo run --quiet --release --manifest-path "$root/Cargo.toml" -p voidlith-cli -- web \
    --dir "$root" --example "$example" --no-default-features --features "$features" \
    --out "$root/target/web/$example"
