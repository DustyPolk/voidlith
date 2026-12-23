# Hourglass art and audio

Every file of the Tech Demo's asset contract. Every image uses only
the 32 colours of `palette.hex`, the style sheet.
`tests/hourglass_assets.rs` loads each file through the engine and checks that.

## The palette

`palette.hex` (and the same as `palette.gpl`): 32 colours and ten ramps, in this order:
rock, sand, water, lava, fungus glow, foliage, cloth, skin, night sky, dawn sky. Load it
with `ctx.assets.load_palette(ctx.gfx, "assets/hourglass/palette.hex")`.

Water (ramp 2) and lava (ramp 3) own their colours, so `Cycle::new(2, ..)` moves only
water and `Cycle::new(3, ..)` only lava. The furnace and burning things use cloth and skin
colours, so they do not cycle with the lava.

## Sprites

All `.aseprite`, all with the palette as the file palette. Glowing things have a hidden
`emissive` layer.

| File | Size | Tags (frames play in the tag's direction) | Events |
|---|---|---|---|
| `hero.aseprite` | 16x24, feet on row 23 | `idle`, `run`, `jump`, `fall`, `dig`, `throw`, `hold_glass`, `hurt` | `hit` on the pick's hit frame (dig), `release` when the bomb leaves the hand (throw), `step` on each foot down (run) |
| `hourglass.aseprite` | 11x17 | `fall` (sand pours down), `rise` (the same frames in reverse: sand pours up) | |
| `clifftop_tree.aseprite` | 36x40 | `stand`, `split` (once), `burnt` (embers glow) | |
| `caverns_fungus.aseprite` | 16x12 | `glow` (breathes), `drowned` (dark, no glow) | |
| `caverns_dam.aseprite` | 40x36 | `whole`, `cracked` (water seeps) | |
| `forge_lever.aseprite` | 12x14 | `up`, `pull` (once), `down` | `pulled` on the last frame of `pull` |
| `forge_furnace.aseprite` | 36x47 | `burn` (the mouth flickers and glows) | |
| `forge_anvil.aseprite` | 24x11 | `idle` | |
| `shaft_beetle.aseprite` | 10x7 | `walk`, `flee` | |
| `caverns_bat.aseprite` | 13x8 | `fly`, `flee` | |
| `forge_rat.aseprite` | 12x7 | `run`, `burn` (flames glow) | |

`dig`, `throw`, `hurt`, `jump` and `pull` play once (repeat 1); the rest loop. In
`hold_glass` both hands hold the hourglass up, a grain climbs its neck, and the sand glows.

## Tilesets and maps

One per set piece: `clifftop`, `shaft`, `caverns`, `forge`. Dawn uses the Clifftop's.
Each has `<piece>.png` (the tiles), `<piece>.tsj` (the Tiled tileset), `<piece>.tmj`
(a blank map), and lighting side files beside the image: `<piece>_n.png` (normals, red
right and green up), `<piece>_o.png` (occluders, on solid tiles) and, for the Caverns and
the Forge, `<piece>_e.png` (glow).

Tiles are 16 px, 8 to a row:

| Ids | What | Solid |
|---|---|---|
| 0-15 | Ground, as Wang corner tiles: id = NW*8 + NE*4 + SW*2 + SE, each 1 where that corner is ground. 0 is empty, 15 is all ground. The tileset's Wang set `ground` paints them with Tiled's terrain brush. | with two or more ground corners |
| 16-19 | Back wall: all-ground two steps darker, four ways round | no |
| 20-23 | The piece's own tiles, below | see below |

| Piece | 20 | 21 | 22 | 23 |
|---|---|---|---|---|
| clifftop | dry grass | dry grass | burnt grass | burnt grass |
| shaft | sand (solid) | sand (solid) | timber beam | timber post |
| caverns | fungus, glowing | fungus, glowing | the same fungus drowned (no glow) | drowned |
| forge | lava surface (glows) | lava (glows) | iron grate (solid) | chain |

The ground's surface is row 8 of an edge tile; grass and fungus stand on row 7, so they go
in the same cell as the edge tile below them. To drown a fungus cell, `set_cell` it from 20
to 22 or from 21 to 23.

Every map has the tile layers `back`, `ground` and `decor`, then the object layers
`markers`, `props`, `creatures`, `lights` and `sounds`, then the terrain layers below. `lights` and `sounds` are empty
for the set pieces to fill. The objects, by name (points unless a size is given):

| Map | markers | props | creatures |
|---|---|---|---|
| clifftop (64x24) | `start`, `dawn`, `shaft_mouth` (rect), `exit` (rect) | `dead_tree` (where the trunk's foot is), `crack` x40 (the pixels the split runs along) | |
| shaft (24x48) | `start`, `sand_pocket`, and the destructible parts the game builds: `gravel`, `plug`, `rubble` (point), `deck`, `post`, `pier`, `door`, `burrow` x4; `ledge`, `exit` (all rects but `start` and `rubble`) | | `beetle` x2 |
| caverns (72x28) | `start`, `flood` (rect: the water behind the dam), `exit` (rect) | `dam`, `fungus` x3 | `bat` x2 |
| forge (48x24) | `start`, `cave_in` (rect), `time_bubble` (rect, around the lavafall), `exit` (rect) | `lever`, `anvil`, `furnace` | `rat` |

### The ground: terrain layers

The ground is not drawn as tiles. The tile layers with the property `terrain` (`ground` and the
layers after the object layers) are made into the piece's destructible terrain when the engine
enters its level. Pixels come from the tile art and each
tile's `material` property says what they are made of. `ground` holds the Wang tiles above
(the Shaft's are lifted one step along the rock ramp, as its rock was); the layers named for a
material (`bedrock`, `rock`, `sand`, `water`, `lava`, `oil`, `metal`, `wood`, `grass`, `drain`, and the
Clifftop's `tree` and `heartwood`) hold what lies in or on the ground: gravel and sand pockets,
the plug, the deck, the dam, the water, the lava pool, crucibles, the grass fringe, the tree,
the hollow under the crust. They draw nothing; their tiles are `<piece>_terrain.png`'s, each
one made of one material (a pixel of another material in the same cell is in the layer for that
material), so a cell can hold a tile in several layers. `extent` holds a clear tile in the first and the last
cell: the terrain is the smallest rectangle that holds all the tiles, and this keeps it the
size of the map, with its top-left pixel at the map's origin, as the pieces assume.

`<piece>_terrain.png` and `.tsj` have no lighting side files: the terrain has its own lighting.
Nothing else draws from them. The Clifftop's `back` layer holds the wall behind its ground
as tiles of `clifftop_terrain.png` (the wall's colours where the old ground had its drawn
pixels), which the piece reads as data and draws as the terrain's back wall. The Clifftop's
`heartwood` layer marks which of the tree's wood does not burn (the piece makes those
pixels its `Heartwood` row, the rest its `DeadWood`), and the `crack` points of its `props` layer
are the pixels the lightning splits the trunk along. Some things are not tiles and stay in
code, on top of the terrain: the glow of the Caverns' moss (a tile's pixel is fully solid;
the glow file `caverns_e.png` says which pixels glow), the back walls of the Shaft and the
Caverns (slabs and boulders by noise), the Forge's lavafall and the Clifftop's Dawn (a
ruin laid over the same ground).

The terrain art was made from what the pieces' setup code had built (noise, gradients and
all), by script, so that every pixel and material is the same as before; to change the
ground, paint over the tiles.

A point is where the thing's feet stand. The Caverns' ceiling has three one-tile cracks
open to the top edge, for god rays; the Forge's ceiling is open above the lava pool, for
the lavafall.

## The title font

`font_title.png`: printable ASCII in 18x18 cells, 16 to a row, a pale fill with a dark
outline. Load it with `ctx.assets.load_font(ctx.gfx, "assets/hourglass/font_title.png",
FontGrid::ascii(18, 18))`. It has A-Z, a-z, 0-9 and `.,!?:;'"-+()/%*=_$`; other
characters are empty.

## Music and sound

Ogg Vorbis, 44.1 kHz stereo.

- `music/theme.ogg` (the title cards), and one variation per set piece:
  `music/clifftop.ogg`, `shaft.ogg`, `caverns.ogg`, `forge.ogg`, `dawn.ogg`. Each file is
  one whole loop: play it with `Play::loop_from(0)`. They share the theme's melody; Dawn's
  is in D major.
- `sfx/pick.ogg`, `sfx/bomb.ogg`, `sfx/thunder.ogg`, and `sfx/whoosh_reverse.ogg` (the
  hourglass turning time back: it swells and stops dead). Nothing plays in reverse: while
  time runs back the engine pauses the effects bus, and the game ducks the music and plays
  this whoosh.

## How it was made, and rebuilding it

`src/` holds the scripts that make every file, and `src/raw/` the PixelLab outputs they
start from. Python needs Pillow, numpy and (for audio) scipy; with uv, prefix each with
`uv run --no-project --with pillow --with numpy --with scipy`. Run them from `src/`:

| Script | Makes |
|---|---|
| `q_tiles.py` | `raw/q_<piece>.png`: PixelLab's Wang tilesets on the palette |
| `tiles.py` | the tilesets, their side files, `.tsj` and `.tmj` |
| `hero.py`, `hourglass.py`, `props.py` | frames and manifests in `target/hourglass/build/` |
| `build_aseprite.lua` | the `.aseprite` files from those manifests, in Aseprite's batch Lua (see its header) |
| `font.py` | `font_title.png` from `raw/font_atlas.png` |
| `audio.py` | `music/` and `sfx/` (needs ffmpeg with libvorbis) |

PixelLab made the four Wang tilesets (on the style sheet), the Forge concept the furnace
is cut from, the dead tree and the title font's glyphs. The hero, the hourglass, the other
props and the creatures are drawn in the scripts. PixelLab's music and sound tools need a
higher subscription tier than the account has, so the music and sound are synthesized in
`audio.py`.
