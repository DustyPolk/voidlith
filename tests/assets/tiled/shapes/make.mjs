// Writes the fixtures for tests/tile_shapes.rs: tiles that collide by their
// drawn shape, and a layer and a tile that are passable. It writes the maps as Tiled would save
// them, without Tiled.
//
//   shapes.tmj   32 by 11 cells of 16 pixels. A ramp of four slopes up to a plateau and the
//                same ramp mirrored down, a half-height block, a floor with one passable
//                cell, a ledge on a layer marked `passable` and a pillar. The hero stands at
//                the foot of the ramp.
//
// Run from anywhere: node tests/assets/tiled/shapes/make.mjs
import { writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = dirname(fileURLToPath(import.meta.url));
const crcTable = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
const crc32 = (buf) => {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
};
const chunk = (type, data) => {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([len, body, crc]);
};
const png = (w, h, rgba) => {
  const head = Buffer.alloc(13);
  head.writeUInt32BE(w, 0);
  head.writeUInt32BE(h, 4);
  head[8] = 8;
  head[9] = 6;
  const rows = [];
  for (let y = 0; y < h; y++) rows.push(Buffer.from([0]), rgba.subarray(y * w * 4, (y + 1) * w * 4));
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  return Buffer.concat([sig, chunk("IHDR", head), chunk("IDAT", deflateSync(Buffer.concat(rows))), chunk("IEND", Buffer.alloc(0))]);
};

const T = 16;
const ELLIPSE_SIDES = 16;
const inside = (poly, px, py) => {
  let odd = false;
  let before = poly[poly.length - 1];
  for (const now of poly) {
    if (now[1] > py !== before[1] > py && px < before[0] + ((py - before[1]) / (now[1] - before[1])) * (now[0] - before[0])) odd = !odd;
    before = now;
  }
  return odd;
};
const rect = (x, y, w, h) => [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
const ellipse = (x, y, w, h) => Array.from({ length: ELLIPSE_SIDES }, (_, k) => {
  const a = (2 * Math.PI * k) / ELLIPSE_SIDES;
  return [x + w / 2 + (w / 2) * Math.cos(a), y + h / 2 + (h / 2) * Math.sin(a)];
});

const slope = [[0, 16], [16, 0], [16, 16]];
const shallow = [[0, 16], [16, 8], [16, 16]];
const tiles = [
  { id: 0, shape: null, poly: rect(0, 0, 16, 16), rgb: [96, 80, 64] },
  { id: 1, shape: { polygon: slope }, poly: slope, rgb: [90, 140, 70] },
  { id: 2, shape: { rect: [0, 0, 16, 8] }, poly: rect(0, 0, 16, 8), rgb: [170, 120, 60] },
  { id: 3, shape: { ellipse: [0, 0, 16, 16] }, poly: ellipse(0, 0, 16, 16), rgb: [150, 150, 170] },
  { id: 4, shape: null, poly: rect(0, 0, 16, 16), rgb: [150, 70, 70], passable: true },
  { id: 5, shape: { polygon: shallow }, poly: shallow, rgb: [70, 120, 150] },
];
const sheet = Buffer.alloc(tiles.length * T * T * 4);
tiles.forEach((t) => {
  for (let y = 0; y < T; y++) {
    for (let x = 0; x < T; x++) {
      if (!inside(t.poly, x + 0.5, y + 0.5)) continue;
      const edge = (x + y) % 5 === 0 ? 20 : 0;
      sheet.set([...t.rgb.map((c) => c + edge), 255], (y * tiles.length * T + t.id * T + x) * 4);
    }
  }
});
writeFileSync(join(dir, "tiles.png"), png(tiles.length * T, T, sheet));

const bool = (name, value) => ({ name, type: "bool", value });
const objectGroup = (shape) => {
  const base = { id: 1, name: "", rotation: 0, type: "", visible: true };
  let object;
  if (shape.polygon) object = { ...base, height: 0, width: 0, x: 0, y: 0, polygon: shape.polygon.map(([x, y]) => ({ x, y })) };
  else {
    const [x, y, width, height] = shape.rect ?? shape.ellipse;
    object = { ...base, height, width, x, y, ...(shape.ellipse ? { ellipse: true } : {}) };
  }
  return { draworder: "index", id: 2, name: "", objects: [object], opacity: 1, type: "objectgroup", visible: true, x: 0, y: 0 };
};
const tileset = {
  columns: tiles.length,
  image: "tiles.png",
  imageheight: T,
  imagewidth: tiles.length * T,
  margin: 0,
  name: "shapes",
  properties: [bool("solid", true)],
  spacing: 0,
  tilecount: tiles.length,
  tiledversion: "1.12.2",
  tileheight: T,
  tilewidth: T,
  tiles: tiles.filter((t) => t.shape || t.passable).map((t) => ({ id: t.id, ...(t.shape ? { objectgroup: objectGroup(t.shape) } : {}), ...(t.passable ? { properties: [bool("passable", true)] } : {}), type: "tile" })),
  type: "tileset",
  version: "1.10",
};
writeFileSync(join(dir, "shapes.tsj"), JSON.stringify(tileset, null, 1) + "\n");

const [W, H] = [32, 11];
const FLIP_H = 0x80000000;
const ground = new Array(W * H).fill(0);
const ledge = new Array(W * H).fill(0);
const put = (grid, col, row, tile, flips = 0) => (grid[row * W + col] = tile + 1 + flips);
const fill = (col, row0, row1, tile = 0) => {
  for (let row = row0; row <= row1; row++) put(ground, col, row, tile);
};
for (let col = 0; col < W; col++) fill(col, 9, 10);
put(ground, 20, 9, 4);
for (let i = 0; i < 4; i++) {
  put(ground, 3 + i, 8 - i, 1);
  fill(3 + i, 9 - i, 8);
  put(ground, 10 + i, 5 + i, 1, FLIP_H);
  fill(10 + i, 6 + i, 8);
}
for (let col = 7; col <= 9; col++) fill(col, 5, 8);
put(ground, 16, 8, 2);
for (let col = 22; col <= 24; col++) put(ledge, col, 5, 0);
put(ground, 28, 8, 3);

const tileLayer = (id, name, data, properties) => ({ class: "tile_layer", data, height: H, id, name, opacity: 1, ...(properties ? { properties } : {}), type: "tilelayer", visible: true, width: W, x: 0, y: 0 });
const object = (id, name, type, x, y, width, height) => ({ height, id, name, opacity: 1, rotation: 0, type, visible: true, width, x, y });
const map = {
  compressionlevel: -1,
  height: H,
  infinite: false,
  layers: [
    tileLayer(1, "ground", ground),
    tileLayer(2, "ledge", ledge, [bool("passable", true), bool("solid", true)]),
    { class: "object_layer", draworder: "topdown", id: 3, name: "things", objects: [object(1, "player", "player", 16, 128, 8, 16)], opacity: 1, type: "objectgroup", visible: true, x: 0, y: 0 },
  ],
  nextlayerid: 4,
  nextobjectid: 2,
  orientation: "orthogonal",
  renderorder: "right-down",
  tiledversion: "1.12.2",
  tileheight: T,
  tilesets: [{ firstgid: 1, source: "shapes.tsj" }],
  tilewidth: T,
  type: "map",
  version: "1.10",
  width: W,
};
writeFileSync(join(dir, "shapes.tmj"), JSON.stringify(map, null, 1) + "\n");
