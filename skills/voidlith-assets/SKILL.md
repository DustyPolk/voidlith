---
name: voidlith-assets
description: Text- and code-first asset authoring, loading, and hot reload on voidlith. Use when creating or editing sprite sheets, Aseprite JSON Sidecars, Tags, slices, 9-slice panels, frame events, PNG packing, palette quantization, Tiled Levels (.tmj/.tsj/.world), runtime Assets loading, side files, auto-normals, or hot reload.
---

# voidlith-assets

Author every asset in standard external formats: Tiled JSON (`.tmj`, `.tsj`, `.world`) for **Level**s and Aseprite JSON **Sidecar**s (`<stem>.json` beside `<stem>.png`) for sprite sheets. Both the `voidlith` CLI and pure-CPU Rust builders validate every document against the engine's own parser before touching disk, so assets authored from code or the terminal open seamlessly in Tiled, Aseprite, the **Object Editor**, and the **Sheet Editor**.

## Format and workflow choices

| Goal | Terminal (`voidlith` CLI) | Rust pure-CPU (`voidlith::assets` / `voidlith::tiled`) |
| --- | --- | --- |
| Inspect, cut, tag, pivot, slice, or add events to a sprite sheet | `voidlith sheet inspect\|init\|grid\|tag\|duration\|pivot\|slice\|event` | `SidecarBuilder`, `SidecarSlice`, `SidecarSliceKey`, `SheetEdit`, `edit_sidecar` |
| Pack frame PNGs into a strip/grid sheet or quantize to a palette | `voidlith sheet pack`, `voidlith sheet quantize` | `pack_sheet`, `pack_png_strip`, `quantize_rgba`, `quantize_png_with_palette_file` |
| Create or edit Tiled tilesets, maps, tile fills, layer properties, objects, or worlds | `voidlith map inspect\|tileset\|create\|world\|fill\|layer-prop\|object` | `TilesetBuilder`, `TileLayerBuilder`, `TiledObjectBuilder`, `ObjectLayerBuilder`, `TiledMapBuilder`, `TiledWorldBuilder`, `fill_map_layer`, `set_map_layer_property`, `edit_map` |
| Batch-validate every asset in a project with zero GPU | `voidlith check [path] [--json]` | `TiledMap::read`, `Tileset::read`, `TiledWorld::read`, `decode_sheet_with` |
| Load and hot-reload art, palettes, fonts, and maps at runtime | — | `Assets::load_sheet_with`, `Assets::load_png_with`, `Assets::load_palette`, `Assets::load_tiled`, `HotReload` |

Pass `--json` to any `voidlith` CLI command for machine-readable stdout (`exit 0` ok, `1` validation error or refusal leaving disk unchanged, `2` CLI usage error).

## Authoring loop

1. **Generate or edit** PNGs, **Sidecar**s, palettes, and Tiled `.tsj`/`.tmj`/`.world` files via `voidlith sheet` / `voidlith map` or the pure-CPU builders.
2. **Validate offline** with `voidlith check` before launching tests or a window.
3. **Load through `Assets`** at runtime (`Assets::load_sheet_with`, `Assets::load_tiled`, `Ctx::enter_level`) and check `Engine::assert_no_errors()` in tests.

## Detailed references

Read the matching reference file for your current task:

- [Sprite sheets and Aseprite JSON **Sidecar**s](references/sheets-and-sidecars.md) — `voidlith sheet` actions, `SidecarBuilder`, `SidecarSlice`, 9-slice panels, frame events, `SheetEdit`, and runtime `SpriteSheet` queries.
- [Tiled **Level**s, tilesets, and worlds](references/tiled-levels.md) — `voidlith map` actions, `TilesetBuilder`, `TiledMapBuilder`, `TiledObjectBuilder`, `TiledWorldBuilder`, engine property conventions, and object classes.
- [PNG packing, palette quantization, and `voidlith check`](references/palettes-and-packing.md) — `pack_sheet`, `pack_png_strip`, OKLab palette quantization, palette formats, and zero-GPU batch validation.
- [Runtime `Assets` loading, side files, auto-normals, and hot reload](references/runtime-loading-and-hot-reload.md) — `LoadOpts`, `_n`/`_e`/`_o`/`_h`/`_g` side files, `Normals::Bevel`/`Normals::FromHeight`, and `HotReload` behavior and gotchas.
