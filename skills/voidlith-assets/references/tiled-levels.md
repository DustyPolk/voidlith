# Tiled **Level**s, tilesets, and worlds

A **Level** is data, not code: a single Tiled map (`.tmj`/`.tmx`) or a Tiled `.world` file placing multiple maps side by side. Both `voidlith map` and the pure-CPU Rust builders emit validated standard Tiled JSON (`.tmj`, `.tsj`, `.world`) checked against `TiledMap::read`, `Tileset::read`, and `TiledWorld::read` before touching disk.

## CLI recipes (`voidlith map`)

```bash
# Inspect any .tmj, .tmx, .tsj, .tsx, or .world file
voidlith map inspect assets/maps/dungeon.tmj --json

# 1. Create an external tileset (.tsj) with solid/terrain material conventions
voidlith map tileset assets/maps/tiles.tsj \
  --name dungeon_tiles --image ../art/tiles.png \
  --tile-w 16 --tile-h 16 --columns 8 --count 32 \
  --solid 0,1,2,3 --material 0:rock --material 4:water --normals bevel:2

# 2. Create a map (.tmj) referencing the tileset with tile, solid, terrain, and object layers
voidlith map create assets/maps/room1.tmj \
  --width 30 --height 18 --tile-w 16 --tile-h 16 \
  --tileset 1:tiles.tsj \
  --tile-layer bg \
  --solid-layer walls \
  --terrain-layer ground \
  --layer-prop walls:layer=10 \
  --object-layer entities

# 3. Fill regions or individual cells (1-based global tile IDs; 0 clears a cell).
#    A gid that is not a tile of one of the map's tilesets is refused, with the valid range.
voidlith map fill assets/maps/room1.tmj --layer walls --gid 1 --rect 0,16,30,2 --rect 0,0,1,18
voidlith map fill assets/maps/room1.tmj --layer ground --gid 5 --cell 10,15 --cell 11,15

# 4. Set custom tile-layer properties in place (depth, material shader, or custom keys)
voidlith map layer-prop assets/maps/room1.tmj --layer bg layer 2 --type int
voidlith map layer-prop assets/maps/room1.tmj --layer ground material shaders/moss.wgsl --type file

# 5. Edit objects in place (uses the same byte-preserving writer as the Object Editor)
voidlith map object assets/maps/room1.tmj add entry --name start --x 48 --y 240
voidlith map object assets/maps/room1.tmj rename 1 entrance
voidlith map object assets/maps/room1.tmj add solid --x 120 --y 200
voidlith map object assets/maps/room1.tmj move 2 --x 140 --y 196
voidlith map object assets/maps/room1.tmj resize 2 --w 32 --h 16
voidlith map object assets/maps/room1.tmj add light --x 160 --y 180
voidlith map object assets/maps/room1.tmj set-prop 3 radius 96
voidlith map object assets/maps/room1.tmj set-prop 4 file ../audio/hum.wav --type file
voidlith map object assets/maps/room1.tmj delete 2

# 6. Assemble multi-map Levels into a .world file. Every map must already exist.
voidlith map create assets/maps/room2.tmj \
  --width 30 --height 18 --tile-w 16 --tile-h 16 \
  --tileset 1:tiles.tsj --tile-layer bg
voidlith map world assets/maps/overworld.world \
  --map room1.tmj:0,0:480,288 \
  --map room2.tmj:480,0:480,288 \
  --only-adjacent
```

## A game's own object classes

`map object add <class>` accepts the engine's classes (`player`, `spawn`, `light`, `sound`, `door`, `bubble`, `entry`, `solid`) and any object class the game declares in its own Tiled project: a `*.tiled-project` file in the map's folder or a folder above it (for example `game.tiled-project` at the game root). A class that neither has, such as a typo, is refused with the list of classes there are. Declare a class once, as a custom class used as an object, with the members and defaults a map's objects start from:

```json
{
  "propertyTypes": [
    {
      "id": 1,
      "name": "coin",
      "type": "class",
      "useAs": ["object"],
      "members": [
        {"name": "value", "type": "int", "value": 1},
        {"name": "chime", "type": "file", "value": ""}
      ]
    }
  ]
}
```

```sh
voidlith map object assets/maps/room1.tmj add coin --x 64 --y 48 --name first_coin
voidlith map object assets/maps/room1.tmj set-prop 5 value 10
```

`set-prop` types a value by the member's type, so `value` is written as an `int`. The project file lists only the game's classes; the engine's are built in. Opening the file in Tiled shows the same classes in its class menu. The game reads such an object with `Tilemap::objects_of_class("coin")`. Unlike the engine's classes, a map's `coin` objects are not filled in with the members they leave out, so read them with a default, as in `object.number("value", 1.0)`.

## Pure-CPU Rust builders (`voidlith::tiled` / `voidlith_sim::tiled`)

Available under the `tiled` feature (included in `game-2d`) with zero GPU dependency:

```rust
use glam::Vec2;
use voidlith::tiled::{
    Gid, ObjectLayerBuilder, TileLayerBuilder, TiledMapBuilder,
    TiledObjectBuilder, TiledWorldBuilder, TilesetBuilder,
};
use voidlith::world::tilemap::Prop;

// External tileset (.tsj)
TilesetBuilder::from_image("dungeon", "../art/tiles.png", 16, 16, 8, 32)
    .image_size(128, 64)
    .tile_solid(0, true)
    .tile_material(0, "rock")
    .tile_normals(0, "bevel:2")
    .tile_emissive(6, 0.8)
    .write("assets/maps/tiles.tsj")?;

// Map (.tmj)
let walls = TileLayerBuilder::new("walls", 30, 18)
    .solid(true)
    .layer(10)
    .fill_rect(0, 16, 30, 2, Gid(1));

let ground = TileLayerBuilder::new("ground", 30, 18)
    .terrain(true)
    .fill_rect(4, 14, 6, 2, Gid(1));

let entities = ObjectLayerBuilder::new("entities")
    .layer(20)
    .ysort(true)
    .object(TiledObjectBuilder::entry("start", Vec2::new(48.0, 240.0)))
    .object(TiledObjectBuilder::player("hero", Vec2::new(48.0, 240.0), Vec2::new(12.0, 16.0)))
    .object(TiledObjectBuilder::light("torch", Vec2::new(120.0, 200.0))
        .property("radius", Prop::Number(96.0)))
    .object(TiledObjectBuilder::door(
        "exit",
        Vec2::new(448.0, 208.0),
        Vec2::new(16.0, 32.0),
        "room2.tmj",
        "west",
    ));

TiledMapBuilder::new(30, 18, 16, 16)
    .external_tileset(1, "tiles.tsj")
    .tile_layer(walls)
    .tile_layer(ground)
    .object_layer(entities)
    .write("assets/maps/room1.tmj")?;

// Multi-map .world
TiledWorldBuilder::new()
    .map_sized("room1.tmj", Vec2::ZERO, (480, 288))
    .map_sized("room2.tmj", Vec2::new(480.0, 0.0), (480, 288))
    .only_show_adjacent_maps(true)
    .write("assets/maps/overworld.world")?;
```

### Builder API summary

- **`TilesetBuilder`**: `from_image`, `collection`, `image_size`, `margin`, `spacing`, `collection_tile`, `collection_tile_rect`, `property`, `solid`, `material`, `emissive`, `normals`, `aseprite`, `tile_property`, `tile_solid`, `tile_material`, `tile_emissive`, `tile_normals`, `tile_animation`, `tile_collision_rect`, `to_json`, `write`.
- **`TileLayerBuilder`**: `new`, `set_cell`, `fill`, `fill_rect`, `set_cells`, `layer`, `solid`, `terrain`, `material`, `parallax`, `offset`, `opacity`, `visible`, `property`.
- **`TiledObjectBuilder`**: `rect`, `point`, `tile`, `entry`, `spawn`, `player`, `light`, `sound`, `solid`, `solid_tile`, `door`, `bubble`, `id`, `rotation`, `visible`, `gid`, `property`.
- **`ObjectLayerBuilder`**: `new`, `object`, `layer`, `ysort`, `draw`, `draw_order_index`, `parallax`, `offset`, `opacity`, `visible`, `property`.
- **`TiledMapBuilder`**: `new`, `external_tileset`, `embedded_tileset`, `tile_layer`, `object_layer`, `property`, `to_json`, `write`.
- **`TiledWorldBuilder`**: `new`, `map`, `map_sized`, `only_show_adjacent_maps`, `to_json`, `write`.

## Engine Tiled conventions

### Tile layer & tileset properties

| Property | Scope | Effect when loaded |
| --- | --- | --- |
| `solid` (`bool`) | Tile layer, tileset, or tile | Marks cells solid for actor/world collision |
| `terrain` (`bool`) | Tile layer | Converts tiles into destructible `Terrain` pixels when entering a **Level** |
| `material` (`string`) | Tileset, tile, or tile layer | On tiles/tilesets: names the `Terrain` material (`rock` default); on a tile layer: attaches a custom material `.wgsl` file |
| `layer` (`int`, `0..=255`) | Tile layer or object layer | Explicit render layer depth (offset from `base_layer`) |
| `emissive` (`float`) | Tileset or tile | Multiplies tile emissive glow |
| `normals` (`string`) | Tileset or tile | Auto-normal recipe: `"flat"`, `"bevel:1..16"`, `"height"`, or `"height:S"` |
| `aseprite` (`string`) | Tileset | Path to an `.aseprite` source supplying `normal`/`emissive`/`occluder`/`height`/`gloss` layers |
| `ysort` / `draw` (`bool`) | Object layer | Enables y-sorting or automatic tile-object drawing for the layer |

### Standard object classes

| Class | Constructor | Engine handling on `Ctx::enter_level` |
| --- | --- | --- |
| `entry` | `TiledObjectBuilder::entry` | Named **Level** entry point; surviving actors are placed here |
| `player` | `TiledObjectBuilder::player` | Left for game code to spawn via `Ctx::spawn_object` so the game retains the player's `ActorId` |
| `spawn` | `TiledObjectBuilder::spawn` | Auto-spawned via `Ctx::spawn_from_map` |
| `solid` | `TiledObjectBuilder::solid` / `solid_tile` | Auto-spawned as **Moving Solid**s via `Ctx::spawn_solids_from_map`; a `path` property of the object's own (not a class member) naming a polyline or polygon object makes it follow that path (`speed`, `mode`, `wait`, also its own) |
| `light` | `TiledObjectBuilder::light` | Placed world light in `SimState::lights` |
| `sound` | `TiledObjectBuilder::sound` | Positional ambient sound source |
| `door` | `TiledObjectBuilder::door` | Transition trigger carrying `map` and `to` entry properties |
| `bubble` | `TiledObjectBuilder::bubble` | Local time-scale bubble (`rate`) |

Every builder method validates via `TiledMap::parse` / `Tileset::parse` / `TiledWorld::parse` before writing, so invalid GIDs, bad property values, or malformed layouts return `Err` without modifying disk.
