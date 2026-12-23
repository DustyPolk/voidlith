---
status: accepted
---

# Player Prefs are separate from author Settings and never alter simulation determinism

A player's local choices persisted across sessions—audio bus volumes, rebound controls, window mode, vsync, language, and comfort overrides—live in **Player Prefs** stored in the player's user data folder, strictly separate from the game author's `Settings` (`.tuning.json` and **World Save**). **Player Prefs** affect presentation, audio, and input mapping only; they never alter simulation ticks or `SimState::state_hash()`, so loading a **World Save** never overwrites a player's preferences and a **Bug Report** replays bit-for-bit on any developer's machine regardless of either machine's comfort settings.

## Considered Options

- **Store player preferences inside `Settings` / `WorldSave`:** Reuses one struct and serialization path. Rejected: conflates author-tuned art/lighting knobs with player hardware and accessibility choices, and loading a save file or **Bug Report** from another machine would overwrite the player's volumes, window mode, or flash-reduction setting.
- **Allow simulation-altering toggles (such as skipping hit-stop) in Player Prefs:** Offers a broader accessibility checklist inside the engine. Rejected: skipping hit-stop changes held ticks in the simulation timeline, diverging `SimState::state_hash()` and breaking deterministic **Bug Report** replays; games that want gameplay-altering difficulty or hit-stop toggles store them in their own deterministic game state.
- **Dedicated presentation/audio/input-only Player Prefs outside World Save (chosen):** Preserves deterministic replay and keeps player choices orthogonal to game saves.

## Consequences

- Comfort overrides apply strictly at presentation time: `reduce_flashes` evaluates as `author || player`, and `shake_scale` multiplies camera shake at render/view time while leaving `FxPool` ticks deterministic.
- `WorldSave` continues capturing author `Settings` and never captures **Player Prefs**.
- Corrupted player preference files fall back cleanly to defaults while preserving the unreadable file beside them for inspection.
