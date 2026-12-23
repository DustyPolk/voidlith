---
status: accepted
---

# Companion CLI for AI-first authoring, validation, and inspection

`voidlith` adds a companion CLI crate (`crates/voidlith-cli`, producing the `voidlith` binary) so coding agents and game authors can scaffold projects, install portable Agent Skills, batch-validate assets without a GPU, author Tiled maps and Aseprite JSON **Sidecar**s from the terminal, and inspect `.vlbug` **Bug Report**s and `.vlsave` **World Save**s. The CLI is a thin shell over pure-CPU builders and validators in `voidlith-sim` and writes only the existing external formats established by ADR-0006 (Tiled `.tmj`/`.tsj`/`.world`) and ADR-0010 (Aseprite JSON **Sidecar**s); it never introduces an engine-owned scene, sheet, or project file format.

Before this, `voidlith` had no binary targets. Authoring new maps or sprite sheets assumed GUI tools (Tiled, Aseprite, or the in-game **Object Editor** and **Sheet Editor**), validating assets or inspecting `.vlbug` files required compiling a bespoke Rust test binary, and external game repos had no way to install or update agent skills offline.

## Considered Options

- **Library-only Rust helpers and tests.** Keeps the workspace strictly a library crate. Rejected: every asset validation, sprite slicing, map generation, or `.vlbug` inspection step forces an agent to write and compile a throwaway Rust program or ad-hoc Python/Node script, and leaves no offline path to scaffold new games or install skills.
- **Engine-owned text/DSL format for AI authoring.** Easy for LLMs to emit directly. Rejected for the reasons in ADR-0006 and ADR-0010: creates a second format that Tiled, Aseprite, pixl, **Object Editor**, and **Sheet Editor** cannot read or edit.
- **Companion `voidlith-cli` crate backed by `voidlith-sim` builders writing standard formats (chosen).**

## Consequences

- The core `voidlith` library remains a library with no editor and no proprietary formats; games still compile without pulling in `voidlith-cli`.
- Pure-CPU Tiled map/tileset/world builders, extended **Sidecar** authoring (slices, 9-slices, frame events), PNG packing, and palette quantization live in `voidlith-sim` so Rust tests, build scripts, and `voidlith-cli` share one validated implementation.
- Portable game-author skills live in top-level `skills/<name>/SKILL.md` and are embedded in `voidlith-cli` for offline installation (`voidlith skills install`), keeping `.claude/skills/` dedicated to engine-contributor skills.
- Every CLI command supports machine-readable `--json` output alongside concise human-readable text so agents can parse diagnostics without scraping.
