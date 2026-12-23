// Writes the fixtures for tests/levels.rs: the maps of two levels,
// each with objects of the engine's Tiled project's classes `entry` and `spawn`.
//
//   tiles.png       two 8×8 tiles, grey and brown.
//   cave.tmx        written here: a level of one map, with the entry points `start` (a
//                   point) and `east` (a box), two `spawn` objects and a `light`.
//   hall_a.tmx,     written here: the two maps of the level `halls.world`. Both have an
//   hall_b.tmx      entry point called `mid`, which a level may have only once.
//
//   halls.world     written here: `hall_a.tmj` at (0, 0) and `hall_b.tmj` at (128, 32).
//
// Then Tiled itself, with the project loaded, saves each map as `.tmj` (make.js), and its
// `tmxrasterizer` draws the world as `halls.png`.
//
// Run from anywhere: node tests/assets/tiled/levels/make.mjs (needs tiled on PATH).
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
const tiles = Buffer.alloc(16 * 8 * 4);
for (let y = 0; y < 8; y++) {
  for (let x = 0; x < 16; x++) tiles.set(x < 8 ? [128, 128, 128, 255] : [150, 90, 50, 255], (y * 16 + x) * 4);
}
writeFileSync(join(dir, "tiles.png"), png(16, 8, tiles));

const [W, H] = [16, 12];
const object = (id, name, cls, x, y, w, h, props = "") =>
  `  <object id="${id}" name="${name}" type="${cls}" x="${x}" y="${y}"${w ? ` width="${w}" height="${h}"` : ""}>${props}${w ? "" : "<point/>"}</object>`;
const tags = (t) => `<properties><property name="tags" value="${t}"/></properties>`;
// A map whose bottom `rows` rows are the solid tile `tile`.
const map = (tile, rows, objects) => {
  const cells = Array.from({ length: H }, (_, y) => Array(W).fill(y >= H - rows ? tile : 0).join(",")).join(",\n");
  return `<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${W}" height="${H}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="3" nextobjectid="${objects.length + 1}">
 <tileset firstgid="1" name="tiles" tilewidth="8" tileheight="8" tilecount="2" columns="2">
  <image source="tiles.png" width="16" height="8"/>
 </tileset>
 <layer id="1" name="ground" class="tile_layer" width="${W}" height="${H}">
  <properties>
   <property name="solid" type="bool" value="true"/>
  </properties>
  <data encoding="csv">
${cells}
</data>
 </layer>
 <objectgroup id="2" name="things" class="object_layer">
${objects.join("\n")}
 </objectgroup>
</map>
`;
};
writeFileSync(
  join(dir, "cave.tmx"),
  map(1, 2, [
    object(1, "start", "entry", 16, 80),
    object(2, "east", "entry", 104, 64, 8, 16),
    object(3, "slime", "spawn", 24, 72, 8, 8, tags("enemy")),
    object(4, "bat", "spawn", 64, 40, 8, 8, tags("enemy")),
    object(5, "lamp", "light", 64, 16),
  ]),
);
writeFileSync(join(dir, "hall_a.tmx"), map(2, 1, [object(1, "west", "entry", 8, 88), object(2, "mid", "entry", 120, 88), object(3, "rat", "spawn", 40, 80, 8, 8)]));
writeFileSync(join(dir, "hall_b.tmx"), map(1, 1, [object(1, "far", "entry", 96, 72, 8, 16), object(2, "mid", "entry", 0, 88), object(3, "owl", "spawn", 16, 16, 8, 8)]));
// Tiled's scripts cannot load a world without its window, so the world is written here, as
// Tiled writes one, and Tiled's own `tmxrasterizer` draws it: `halls.png` is where Tiled
// puts the two maps.
const hall = (fileName, x, y) => ({ fileName, height: H * 8, width: W * 8, x, y });
writeFileSync(join(dir, "halls.world"), JSON.stringify({ maps: [hall("hall_a.tmj", 0, 0), hall("hall_b.tmj", 128, 32)], onlyShowAdjacentMaps: false, type: "world" }, null, 4) + "\n");

const env = { ...process.env, QT_QPA_PLATFORM: "offscreen" };
execFileSync("tiled", ["--project", project, "-e", join(dir, "make.js")], { env, stdio: "inherit" });
execFileSync("tmxrasterizer", ["--no-smoothing", "--hide-layer", "things", join(dir, "halls.world"), join(dir, "halls.png")], { env, stdio: "inherit" });
