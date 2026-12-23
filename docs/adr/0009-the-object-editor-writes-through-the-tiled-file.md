---
status: accepted
---

# The Object Editor edits a level's objects in the running game and writes through the Tiled file

The engine gains an **Object Editor**: a development tool, a tab of the tuning panel behind `debug-overlay`, that moves, adds, deletes and changes the objects of a **Level**'s maps while the game runs. Every edit is written to the map's Tiled file, and the map hot reload that already follows a save in Tiled applies it. The file stays the only truth, Tiled stays a full editor of the same level, and there is still no engine level format (ADR 0006). This narrows the non-goal of `SPEC.md` 1.2 a second time, from "no editor, no visual scripting, no node tree" to "no editor with its own level format, no visual scripting, no node tree"; the tuning panel otherwise places nothing.

The gap it closes: Tiled cannot show lighting, global illumination, terrain materials, fluid or particles, so lights and props are placed blind, then checked in the game after every save. Tile and terrain painting are not part of it; Tiled does them well.

## Considered Options

- **Keep all editing in Tiled.** No new tool. Rejected: placing a light or a spawn by its look is the slow part of making a level, and Tiled cannot show that look.
- **Change the running objects first, write the file afterwards.** Edits feel instant and nothing respawns. Rejected: a second path from edit to world, which can drift from what a reload of the file gives.
- **An engine-owned editor and level file.** Rejected for the reasons in ADR 0006: it would be a second level format and would compete with Tiled.
- **Write through the Tiled file, applied by the existing hot reload (chosen).**

## Consequences

- Each finished gesture (a released drag, a committed property, an add, a delete) is one write, one reload of that map and one undo step. The reload respawns the actors and Moving Solids the map spawned, as a save in Tiled does; the player is not moved.
- The engine gains a Tiled writer. It edits `.tmj` maps in place: it reads the file from disk before every write, changes only the edited objects' fields, and keeps the order of every key. An object from a template is written as its overrides only. `.tmx` maps stay read-only, because writing XML that Tiled reads back unchanged is a larger job.
- There is no lock against Tiled. When the file changes on disk Tiled offers to reload it; the guide asks the author to save in Tiled before editing in the game. An edit to an object that is no longer in the file is refused, and the error panel says why.
- The editing operations are an API under the `tiled` feature, always compiled, so tests and tools use them without a window. Only the tab is behind `debug-overlay`; a shipped game turns it off.
