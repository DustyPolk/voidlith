---
status: accepted
---

# Foresight looks ahead at the world only, never at the game

**Foresight** shows how the frozen world would play out if an action happened now. The engine copies the world into a second world it keeps for the film: the terrain with its materials, heat, moisture and charge, the flying pixels, the tile maps, the **Moving Solids** and **Fragments**, the Wave Field, the world's clock and the time bubbles. It runs the game's action on the copy and moves the copy with `step_world`, the one list of steps the live tick also runs. Nothing else runs: no `Game::update`, no Lua, no actors, no weather, no particles, no GPU fluid, no sound. The film's promise is therefore about the world by itself: with the weather off, and no actor or game code changing the world, the world after the commit plays out as the film showed, tick for tick.

The action is a plain function with nothing captured, given the world, the game's value and the tuned values. That is what lets the engine run it a second time on the copy, and again for a film pinned in the tuning panel.

## Considered Options

- **Run the whole game ahead: snapshot, tick `update` and the scripts, restore.** It would show enemies and the player too. Rejected: `update` reaches the renderer, the audio and the assets, which cannot be run ahead and taken back; restoring a snapshot starts Lua coroutines again from the top; a snapshot holds edit-log marks in place of terrain pixels, so every game would have to keep edit logs; and input for the ticks ahead does not exist yet, so what the game did in them would be a guess shown as fact.
- **Trace what caused an event after it happened, or rewind one place.** Both look back. Neither lets a player choose by consequences before acting.
- **Draw the future from the live world and undo it with the edit log.** One world, no copy. Rejected: the live world, its random state and its state hash would change with every film, and a film could then change the game.
- **A second copy of the world alone, stepped by the world's own list of steps (chosen).** A copy into kept memory took 0.3 ms in a 1,024 by 512 world, and the list is shared, so the film and the game cannot drift apart when a step changes.

## Consequences

- Left out of every film: actors and what they do to the world, game code, Lua, rain, lightning, a wind that changes during the film, and actions that go on after the moment they happen, such as a thrown charge with a fuse. A game says so to its players, and keeps such things out of a scene whose film it wants exact. The copy's Moving Solids carry and push nobody. Tall grass (ADR-0011) is left out as well: a meadow, its treaders and its footprints are the game's, in no world, so a film's frame draws the present's grass.
- The film is display data. It is in no snapshot, **World Save**, Bug Report or state hash, and `Ctx`, Lua and `Game` cannot read it, so game code cannot come to depend on it. `Engine::foresight_film` is the one view, for tools and tests.
- Every new piece of world state that affects the next tick must be in the copy. `World::copy_from` names every field, so a missing one fails to compile, and the exactness tests run both worlds on past the film's end to find what a field list cannot.
- What a game adds beside the commit must leave the world alone: shake, flashes, sound, particles and hit-stop are safe, and `ctx.impact` is not.
- A film of the whole game stays unbuilt. A game that wants its player or its enemies in the picture draws them itself over the film, from its own state.
