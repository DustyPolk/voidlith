// Writes the map for tests/solids_level.rs, as Tiled would save it,
// without Tiled: the engine's reader fills in the project's class members a map leaves out.
//
//   lift      a box 24 by 4 with the behaviour `test_lift`, the colour #c04020 and a property.
//   crusher   a box 16 by 8 with the behaviour `test_crusher`, in the default colour.
//   plate     a tile object of the brown tile (gid 2), stretched to 16 by 8.
//   wall      a box with no behaviour.
//   flat      a point: no size, so no Moving Solid, and an error in `Assets::take_errors`.
//
// and for tests/solid_paths.rs, solids that follow a path drawn in the map:
//
//   ferry.tmj       the `player` standing on the ferry, a pit in the ground and, over it, `ferry`, on a three-point polyline at 60 pixels
//                   a second; `circuit`, on a polygon at 120; `stairs`, on a once polyline at 60
//                   with 500 ms at each point.
//   bad_paths.tmj   a path that is not in the map, one that is a rectangle, one at 2,000 pixels a second.
//
// Run from anywhere: node tests/assets/tiled/solids/make.mjs
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = dirname(fileURLToPath(import.meta.url));
const [W, H] = [24, 12];
const cells = Array.from({ length: W * H }, (_, i) => (Math.floor(i / W) >= 10 ? 1 : 0));
const str = (name, value) => ({ name, type: "string", value });
const object = (id, name, type, x, y, width, height, extra = {}) => ({ height, id, name, opacity: 1, rotation: 0, type, visible: true, width, x, y, ...extra });

const tmj = (map) => JSON.stringify(map, null, 1) + "\n";
const map = {
  compressionlevel: -1,
  height: H,
  infinite: false,
  layers: [
    { class: "tile_layer", data: cells, height: H, id: 1, name: "ground", opacity: 1, properties: [{ name: "solid", type: "bool", value: true }], type: "tilelayer", visible: true, width: W, x: 0, y: 0 },
    {
      class: "object_layer",
      draworder: "topdown",
      id: 2,
      name: "things",
      objects: [
        object(1, "start", "entry", 16, 72, 0, 0, { point: true }),
        object(2, "lift", "solid", 40, 72, 24, 4, {
          properties: [str("behaviour", "test_lift"), { name: "color", type: "color", value: "#ffc04020" }, { name: "speed", type: "float", value: 1 }],
        }),
        object(3, "crusher", "solid", 120, 8, 16, 8, { properties: [str("behaviour", "test_crusher")] }),
        object(4, "plate", "solid", 152, 56, 16, 8, { gid: 2 }),
        object(5, "wall", "solid", 176, 48, 8, 32),
        object(6, "flat", "solid", 100, 20, 0, 0, { point: true }),
      ],
      opacity: 1,
      type: "objectgroup",
      visible: true,
      x: 0,
      y: 0,
    },
  ],
  nextlayerid: 3,
  nextobjectid: 7,
  orientation: "orthogonal",
  renderorder: "right-down",
  tiledversion: "1.12.2",
  tileheight: 8,
  tilesets: [{ columns: 2, firstgid: 1, image: "tiles.png", imageheight: 8, imagewidth: 16, margin: 0, name: "tiles", spacing: 0, tilecount: 2, tileheight: 8, tilewidth: 8 }],
  tilewidth: 8,
  type: "map",
  version: "1.10",
  width: W,
};
writeFileSync(join(dir, "lift.tmj"), tmj(map));

const [FW, FH] = [32, 14];
const ground = (pit) => Array.from({ length: FW * FH }, (_, i) => (Math.floor(i / FW) >= 11 && !(pit && i % FW >= 10 && i % FW < 22) ? 1 : 0));
const num = (name, type, value) => ({ name, type, value });
const route = (id, name, x, y, points, closed = false) => ({ ...object(id, name, "", x, y, 0, 0), [closed ? "polygon" : "polyline"]: points.map(([px, py]) => ({ x: px, y: py })) });
const level = (cells, objects) => ({
  ...map,
  height: FH,
  width: FW,
  layers: [
    { ...map.layers[0], data: cells, height: FH, width: FW },
    { ...map.layers[1], objects },
  ],
  nextobjectid: 1 + Math.max(...objects.map((o) => o.id)),
});
const entry = object(1, "start", "entry", 16, 80, 0, 0, { point: true });

writeFileSync(
  join(dir, "ferry.tmj"),
  tmj(
    level(ground(true), [
      entry,
      object(9, "hero", "player", 64, 68, 8, 16),
      object(2, "ferry", "solid", 56, 84, 24, 4, { properties: [num("path", "object", 10), num("speed", "float", 60), str("mode", "back_and_forth")] }),
      route(10, "ferry route", 56, 84, [[0, 0], [96, 0], [96, -24]]),
      object(3, "circuit", "solid", 192, 24, 16, 4, { properties: [num("path", "object", 11), num("speed", "float", 120)] }),
      route(11, "circuit route", 192, 24, [[0, 0], [32, 0], [32, 24], [0, 24]], true),
      object(4, "stairs", "solid", 16, 40, 16, 4, { properties: [num("path", "object", 12), num("speed", "float", 60), str("mode", "once"), num("wait", "int", 500)] }),
      route(12, "stairs route", 16, 40, [[0, 0], [40, 0], [40, 16]]),
    ]),
  ),
);

writeFileSync(
  join(dir, "bad_paths.tmj"),
  tmj(
    level(ground(false), [
      entry,
      object(2, "lost", "solid", 16, 40, 16, 4, { properties: [num("path", "object", 99)] }),
      object(3, "boxed", "solid", 16, 56, 16, 4, { properties: [num("path", "object", 11)] }),
      object(11, "not a path", "", 64, 56, 40, 8),
      object(4, "fast", "solid", 16, 72, 16, 4, { properties: [num("path", "object", 12), num("speed", "float", 2000)] }),
      route(12, "fast route", 16, 72, [[0, 0], [200, 0]]),
      object(5, "zigzag", "solid", 16, 24, 16, 4, { properties: [str("mode", "zigzag"), num("path", "object", 13)] }),
      route(13, "zigzag route", 16, 24, [[0, 0], [40, 0]]),
    ]),
  ),
);
