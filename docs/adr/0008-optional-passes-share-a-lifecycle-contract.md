---
status: accepted
---

# Optional Passes share a lifecycle contract; encoding stays per pass

Every **Optional Pass** in `voidlith-gfx` reports its lifecycle through one internal trait (`OptionalPass`): its VRAM, its compiled pipelines, and the rebuild and install of its pipelines on a shader hot reload. Its encoding, inspector view, `ran_on` and upload counts stay per pass, because each feeds one named slot that a list would not iterate. Every rebuild takes the same inputs (`&Build` and the renderer's whole `Layouts`). The renderer lists its Optional Passes in one place (`Renderer::passes` and `passes_mut`, in the same order; a hot reload checks each pass's address so it installs only that pass's own pipelines), and the VRAM and pipeline totals and hot reload iterate that list instead of naming each pass. The engine's shader modules are declared once, in a Rust data file that `build.rs` and the crate both read; `build.rs` generates the embedded shader table from it. The list covers 22 passes: the feature-gated GI, trails, feedback, volumetrics, water, fog, palette mask, inspector, fluid, the three world mirrors (terrain, Moving Solids, tile maps), custom passes and materials, and the lazily built raster, contact shadows, quantize, frame history, bloom, distortion, grass and the marks of Foresight's film.

Before this, adding one pass touched about 28 places in 8 files, each disabled pass repeated every lifecycle method in a hand-written stand-in, and the totals were sums kept by hand.

## Considered Options

- **Delete the zero-size stand-ins** and gate each field and each call site with `cfg`. Rejected: each pass would add two or three `cfg` blocks back into the frame's encoding code, which is free of them today. The stand-ins stay; the trait's default methods mean a stand-in keeps only its per-pass methods (`new`, `encode`, and where it has them its inspector view and diagnostics) and no lifecycle copies.
- **Put `encode` into the contract** with one shared frame context. Rejected for now: the passes' inputs really differ (fog takes viewers and a fog map, water a batch, fluid its splats), so a shared context would be a wide struct of everything. Unifying how passes are encoded belongs to a frame plan that decides which passes run and what each reads, not to the lifecycle.
- **Declare the passes with a `macro_rules!` list** that generates fields, totals and the hot-reload tuple. Rejected: it saves one line per pass but hides the wiring from a reader and from go-to-definition. The list is two ordinary methods returning trait objects; hot reload stages each pass's new pipelines as a type-erased value that only that pass installs.
- **Name each pass's shader modules in the contract**, so that hot reload rebuilds only what changed. Rejected as a new behaviour outside this change; the shader data file stays keyed by feature, and a test ties its features to the passes.

## Consequences

- GPU timing rows (`PASS_NAMES`) are not part of the contract: they describe the order of the whole frame, core passes included.
- A pass left off the list drops out of the totals, which `tests/lazy_passes.rs` catches; a shader file left out of the data file is caught by a CPU test that compares it with `shaders/`.
