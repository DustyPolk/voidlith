---
status: accepted
---

# In-game tools write existing formats, never their own: the Sheet Editor writes Aseprite JSON

The engine gains a second in-game development tool, the **Sheet Editor**: a tab of the tuning panel, behind `debug-overlay`, that sets a sheet's grid, **Tag**s, frame durations and pivot and writes them to the sheet's **Sidecar**, the Aseprite JSON file beside its PNG. With it, `load_sheet` learns to read a PNG through its sidecar, or cut a PNG with none into a grid, so the sprite sheets of asset packs play as animations without Aseprite. This generalises ADR 0009: an in-game tool may change content in the running game when it writes a format an outside tool already owns (Tiled for levels, Aseprite JSON for sheets) and the hot reload applies it. It never writes a format of the engine's own. `SPEC.md` 1.2 is narrowed to match: art is drawn in Aseprite or pixl; its cutting and timing may be set in the game.

The gap it closes: a PNG sheet loads as one still sprite, so a game that buys an asset pack writes its own frame list.

## Considered Options

- **Frame size and ranges in code only.** No file, no tool. Rejected: timing and tags are tuned by eye, and a rebuild per change is the loop the tuning panel exists to remove.
- **The engine's own animation file.** Rejected for the reasons in ADR 0006: a second format, and one that no other tool reads.
- **Leave sheet editing to Aseprite or pixl.** They already export Aseprite JSON, and the loader reads it. Kept as the main path for art made in them. Rejected as the only path: a bare pack PNG would need a round trip through an editor to gain its tags.
- **Aseprite JSON sidecars, read by the loader and written by an in-game tab (chosen).**

## Consequences

- The Sheet Editor edits only sidecars it wrote itself (`meta.app` is `voidlith`) and makes new ones for bare grids. Sidecars from Aseprite, pixl or another exporter are read-only in the tab, because their next export would overwrite an edit without a word.
- Its own sidecars are written whole, in Aseprite's array layout and a stable key order. (The Object Editor splices Tiled files byte by byte because those files are the author's.)
- A sheet reload finds each playing animation's tag again by name, for `.aseprite` sheets too. A tag that is gone falls back to the sheet's first tag, and the reload reports it.
- Edits follow the Object Editor's rules: read before every write, one write per finished gesture, refusals change nothing, Ctrl+Z for up to 64 edits.
