---
status: accepted
---

# A Level is data, and Tiled is the level format

The engine gains a **Level**: one unit of world content that it enters and leaves as a whole. A level is data, not code: one Tiled map, or one Tiled `.world` file that places several maps side by side. It owns its tile maps, terrain, actors, moving solids, lights, particles, fluid and paint. Exactly one level is entered at a time. This narrows the non-goal "no editor, no scene format" to "no editor, no visual scripting, no node tree": Tiled was already the level format in practice, and the engine now says so.

Before this, the engine had no such concept and each example changed levels by hand in its own way. Hourglass cleared the world itself between **Set Pieces** and parsed its maps a second time as JSON, because the engine's parser was private and tied to the renderer.

## Considered Options

- **Leave it to each game.** Keeps the engine small. Rejected: three examples wrote three different versions, and a **World Save** could not say which maps it needed.
- **A Rust trait per level, with setup and leave steps,** as Hourglass's set pieces have. Rejected: a level in code cannot be named by a save, read by a tool, or reloaded while the game runs.
- **The engine's own level file.** Rejected: it would need an editor, which stays a non-goal, and Tiled's map and `.world` files already hold everything a level needs.
- **A tree of nodes or a stack of scenes.** Rejected: it forces a structure on the game's data, against the goal that the game owns its data.
- **A level is a Tiled map or `.world` file that the engine loads, with one hook on the game (chosen).**

## Consequences

- Levels are optional. The calls that load maps and create terrain stay public, and a level is a layer on top of them.
- The Tiled parser becomes public and needs no GPU, so games and tools can read tile ids, objects and properties without drawing a map.
- A tile layer with the `terrain` property becomes destructible terrain when the level is entered. Each tile's `material` property names a row of the materials table, rock by default. All terrain layers of a level merge into its one terrain.
- A game asks to enter a level at a named entry point, a Tiled object of its own class. The change happens at the end of the tick. Actors marked to survive are placed at the entry point. Everything else the level owned is removed. Settings, palette, weather, music, loaded art and scripts stay with the game.
- The engine shows no loading screen. A game wraps the change in a transition if it wants one.
- A World Save records its level, and loading the save enters that level first. Rewind cannot go back past a level change.
- A level is rebuilt from its file on every entry, so a tunnel dug before leaving is gone on return. Remembering a level by keeping its World Save is a later, optional step.
- Neighbouring levels are not streamed in and out. A world too large for one terrain texture needs more than this.
