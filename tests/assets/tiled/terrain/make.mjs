// Writes the fixtures for tests/level_terrain.rs: maps whose tile
// layers have the property `terrain`, which a level makes its destructible terrain of.
//
//   mats.png, mats.tsx   five 8×8 tiles: sand ("sand"), bedrock ("Bedrock"), plain (no
//                        material), a tile that names a material the table lacks
//                        ("slime"), and a pink backdrop.
//   ground.tmx           6×4 cells of 8×8: a `sky` layer of backdrop, and a `ground` terrain
//                        layer over it with one tile of each kind.
//   pair.world           `pair_a.tmj` at (0, 0) and `pair_b.tmj` at (40, 8); the second
//                        map's terrain layer has an offset.
//   flips.tmx            the tall-tile fixture's map (tests/assets/tiled/tall), both its
//                        layers made terrain layers: tiles of 8×16 and 16×24 in 8×8 cells,
//                        flipped every way.
//   infinite.tmx         ground.tmx as an infinite map, with tiles left of and above its
//                        cell (0, 0): its chunks reach negative coordinates.
//   cells16.tmx          16×16 cells holding 8×8 pictures (smaller than the cell) and a
//                        16×24 picture (larger), flipped.
//
// Tiled itself, with the project loaded, saves each map as `.tmj` (make.js), and its
// `tmxrasterizer` draws `ground.png`, `pair.png` (without the `sky` layer), `flips.png`,
// `cells16.png` and `infinite.png` (without `sky`; its top-left is the cell (-16, -16)): what the terrain must be where Tiled shows a tile.
//
// Run from anywhere: node tests/assets/tiled/terrain/make.mjs (needs tiled and tmxrasterizer on PATH).
import { writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = dirname(fileURLToPath(import.meta.url));
const project = join(dir, "../../../../assets/tiled/voidlith.tiled-project");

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
/** An RGBA PNG from rows of characters and a legend of colours; "." is clear. */
function png(name, rows, legend) {
  const w = rows[0].length, h = rows.length;
  const raw = Buffer.alloc((w * 4 + 1) * h);
  rows.forEach((row, y) => {
    [...row].forEach((ch, x) => {
      if (ch !== "." && !legend[ch]) throw new Error(`${name}: no colour for ${ch}`);
      const c = ch === "." ? [0, 0, 0, 0] : [...legend[ch], 255];
      c.forEach((v, i) => (raw[y * (w * 4 + 1) + 1 + x * 4 + i] = v));
    });
  });
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr.set([8, 6, 0, 0, 0], 8);
  const sig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  writeFileSync(join(dir, name), Buffer.concat([sig, chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]));
}

// Five tiles side by side, each with a lopsided mark. No colour is black, the engine's sky in
// the test.
const tile = (rows) => rows;
const tiles = [
  tile(["ssssssss", "ssSsssss", "ssssssss", "sssssSss", "ssssssss", "sSssssss", "ssssssss", "ssssssSs"]),
  tile(["bbbbbbbb", "bBbbbbbb", "bbbbbbbb", "bbbbbBbb", "bbbbbbbb", "bbbBbbbb", "bbbbbbbb", "bbbbbbbB"]),
  tile(["pppppppp", "ppPppppp", "pppppppp", "pppppppp", "pppPpppp", "pppppppp", "ppppppPp", "pppppppp"]),
  tile(["gggggggg", "gGgggggg", "gggggggg", "gggggggg", "gggggGgg", "gggggggg", "gggggggg", "gggggggG"]),
  tile(["kkkkkkkk", "kKkkkkkk", "kkkkkkkk", "kkkkkkkk", "kkkkkkkk", "kkkkkkkk", "kkkkkKkk", "kkkkkkkk"]),
];
png("mats.png", tiles[0].map((_, y) => tiles.map((t) => t[y]).join("")), {
  s: [225, 195, 110], S: [255, 235, 160],
  b: [70, 70, 90], B: [110, 110, 140],
  p: [150, 100, 60], P: [190, 140, 90],
  g: [60, 160, 70], G: [120, 220, 130],
  k: [220, 80, 160], K: [255, 160, 210],
});

const head = `<?xml version="1.0" encoding="UTF-8"?>\n`;
const material = (id, name) => ` <tile id="${id}">\n  <properties>\n   <property name="material" value="${name}"/>\n  </properties>\n </tile>\n`;
writeFileSync(join(dir, "mats.tsx"), head + `<tileset version="1.10" tiledversion="1.12.2" name="mats" tilewidth="8" tileheight="8" tilecount="5" columns="5">
 <image source="mats.png" width="40" height="8"/>
${material(0, "sand")}${material(1, "Bedrock")}${material(3, "slime")}</tileset>
`);

const SAND = 1, BEDROCK = 2, PLAIN = 3, SLIME = 4, BACKDROP = 5;

/** A layer from a list of rows of gids (numbers, 0 for none); layer data as Tiled saves it. */
const layer = (id, name, w, rows, props = "") => {
  const gids = new Uint32Array(rows.flat());
  const data = deflateSync(Buffer.from(gids.buffer)).toString("base64");
  const properties = props ? `  <properties>\n${props}  </properties>\n` : "";
  return ` <layer id="${id}" name="${name}" class="tile_layer" width="${w}" height="${rows.length}">\n${properties}  <data encoding="base64" compression="zlib">\n   ${data}\n  </data>\n </layer>\n`;
};
const terrain = `   <property name="terrain" type="bool" value="true"/>\n`;
const offset = (x, y) => ` offsetx="${x}" offsety="${y}"`;
const map = (name, w, h, tw, th, body, sets = ` <tileset firstgid="1" source="mats.tsx"/>\n`) =>
  writeFileSync(join(dir, name), head + `<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${w}" height="${h}" tilewidth="${tw}" tileheight="${th}" infinite="0" nextlayerid="9" nextobjectid="1">\n${sets}${body}</map>\n`);

// ground.tmx: a backdrop everywhere; the terrain over it holds one tile of each kind in its
// third row and plain tiles below.
const sky = Array.from({ length: 4 }, () => Array(6).fill(BACKDROP));
map("ground.tmx", 6, 4, 8, 8, layer(1, "sky", 6, sky) + layer(2, "ground", 6, [Array(6).fill(0), Array(6).fill(0), [SAND, BEDROCK, PLAIN, SLIME, 0, 0], Array(6).fill(PLAIN)], terrain));

// pair_a.tmx and pair_b.tmx: two maps of a level that is `pair.world`.
const row = (w, cells) => Array.from({ length: w }, (_, i) => cells[i] ?? 0);
map("pair_a.tmx", 6, 4, 8, 8, layer(1, "ground", 6, [row(6, []), row(6, []), row(6, [PLAIN, PLAIN, SAND]), row(6, [PLAIN, PLAIN, PLAIN, PLAIN])], terrain));
map("pair_b.tmx", 6, 4, 8, 8, layer(1, "sky", 6, [row(6, []), row(6, []), row(6, []), row(6, [BACKDROP])]) +
  layer(2, "ground", 6, [row(6, []), row(6, [0, BEDROCK, BEDROCK]), row(6, [0, BEDROCK, 0, 0, SAND]), row(6, [])], terrain).replace(`class="tile_layer"`, `class="tile_layer"${offset(3, -2)}`));
writeFileSync(join(dir, "pair.world"), JSON.stringify({ maps: [{ fileName: "pair_a.tmj", height: 32, width: 48, x: 0, y: 0 }, { fileName: "pair_b.tmj", height: 32, width: 48, x: 40, y: 8 }], onlyShowAdjacentMaps: false, type: "world" }, null, 4) + "\n");

// cells16.tmx: 16×16 cells with the tall-tile fixture's 8×8 ground tile and 16×24 tower.
const [GROUND, STONE, TOWER] = [1, 2, 3];
const [H, V, D] = [0x80000000, 0x40000000, 0x20000000];
const cells16 = [
  row(6, []),
  row(6, [0, 0, 0, TOWER | D, 0, TOWER | V]),
  row(6, [TOWER, 0, 0, 0, 0, 0]),
  row(6, [GROUND, STONE | H, GROUND | D, STONE | V, TOWER, GROUND | D | H]),
];
map("cells16.tmx", 6, 4, 16, 16, layer(1, "ground", 6, cells16, terrain), ` <tileset firstgid="1" source="../tall/ground.tsx"/>\n <tileset firstgid="3" source="../tall/big.tsx"/>\n`);

const env = { ...process.env, QT_QPA_PLATFORM: "offscreen" };
execFileSync("tiled", ["--project", project, "-e", join(dir, "make.js")], { env, stdio: "inherit" });
for (const name of ["ground", "flips", "cells16", "infinite"]) {
  execFileSync("tmxrasterizer", ["--no-smoothing", ...(name === "infinite" ? ["--hide-layer", "sky"] : []), join(dir, `${name}.tmx`), join(dir, `${name}.png`)], { env, stdio: "inherit" });
}
execFileSync("tmxrasterizer", ["--no-smoothing", "--hide-layer", "sky", join(dir, "pair.world"), join(dir, "pair.png")], { env, stdio: "inherit" });
console.log("wrote the terrain fixtures in", dir);
