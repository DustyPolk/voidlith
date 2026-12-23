---
status: accepted
---

# Rust-first engine with opt-in Luau scripting

`voidlith` optimizes first for Rust game authors and AI coding agents using deterministic headless verification, `voidlith-cli`, and portable skills. Luau scripting remains an opt-in feature for actor behaviours and rapid gameplay iteration rather than a co-equal mirror of the entire engine; new engine subsystems (such as **Player Prefs**, **Menu Kit**, and Rust actor behaviours) do not require 1:1 Luau bindings unless scripting genuinely benefits from them.

## Considered Options

- **Maintain 1:1 Luau parity across every engine subsystem:** Exposes every new feature (custom materials, tweens, menus, settings, web-embedded Luau) identically in Rust and Luau. Rejected: doubles the public surface, complicates feature-gate matrices and web builds (Luau pulls in C++ `luau0-src`), and slows delivery of ship-ready game foundations.
- **Remove Luau altogether:** Shrinks the crate and dependency tree. Rejected: Luau remains valuable for hot-reloaded actor behaviours and games that intentionally opt in.
- **Rust-first primary surface with opt-in Luau (chosen):** Keeps Rust ergonomics, zero-GPU CLI tooling, and pure-Rust web builds first-class while preserving Luau where it pays for itself.

## Consequences

- New engine features land in Rust first; Luau bindings are added only when a concrete gameplay scripting use case justifies them.
- Pure Lua-parity or web-Lua proposals (such as Luau-authored materials, Luau tweens, or web Luau) are deferred or closed unless a real game requires them.
- `game-2d` and `voidlith new` stay Rust-first with Luau off by default.
