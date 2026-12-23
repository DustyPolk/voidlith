// Writes the fixture for tests/tiled_objects.rs: tile objects, which the
// engine draws as Tiled does. It writes a tileset of a pillar and a crate and two maps, then
// has Tiled's own `tmxrasterizer` draw the first, so that the test compares the engine's
// picture with Tiled's. The ground, the trees and the tower are the
// ones of tests/assets/tiled/tall.
//
//   objects.tmx  12 by 8 cells: tile objects plain, mirrored, turned, stretched,
//                overlapping, animated and hidden, on an object layer drawn top-down and on
//                one drawn in file order. objects.png is Tiled's picture of it at 0 ms,
//                objects_600.png at 600 ms, when the pine shows its second frame.
//   pillars.tmx  a y-sorted object layer with a pillar, which collides at its base only,
//                and a crate, which is solid and has no shapes.
//
// Then make.js has Tiled save both maps as .tmj and props.tsx as props.tsj; pillars.tmj is
// pointed at props.tsj, so that the collision shapes are read from Tiled's JSON too.
//
// Run from anywhere: node tests/assets/tiled/objects/make.mjs (needs tmxrasterizer on PATH).
import { readFileSync, writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = dirname(fileURLToPath(import.meta.url));

// --- PNG -----------------------------------------------------------------------------------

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
    if (row.length !== w) throw new Error(`${name}: row ${y} is ${row.length} wide, not ${w}`);
    [...row].forEach((ch, x) => {
      const c = ch === "." ? [0, 0, 0, 0] : [...legend[ch], 255];
      if (!legend[ch] && ch !== ".") throw new Error(`${name}: no colour for ${ch}`);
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

// --- The pillar and the crate --------------------------------------------------------------
// A pillar of 8 by 16, whose collision shape is its base, the bottom 4 rows; and a crate in
// the bottom half of an 8 by 16 picture, solid and with no shapes. No colour is black.

png("props.png", [
  ".cccccc.........",
  "cCCCCCCc........",
  ".pppppp.........",
  ".pPpppp.........",
  ".pPpppp.........",
  ".pPpppp.........",
  ".pPpppp.........",
  ".pPpppp.........",
  ".pPpppp.kkkkkkkk",
  ".pPpppp.kKkkkkKk",
  ".pPpppp.kkKkkKkk",
  ".pPpppp.kkkKKkkk",
  "cCCCCCCckkkKKkkk",
  "cccccccckkKkkKkk",
  "cccccccckKkkkkKk",
  "cccccccckkkkkkkk",
], { c: [170, 160, 150], C: [200, 190, 180], p: [140, 130, 125], P: [185, 175, 165], k: [150, 100, 50], K: [110, 70, 30] });

const head = `<?xml version="1.0" encoding="UTF-8"?>\n`;
writeFileSync(join(dir, "props.tsx"), head + `<tileset version="1.10" tiledversion="1.12.2" name="props" tilewidth="8" tileheight="16" tilecount="2" columns="2">
 <image source="props.png" width="16" height="16"/>
 <tile id="0">
  <objectgroup draworder="index" id="2">
   <object id="1" x="0" y="12" width="8" height="4"/>
  </objectgroup>
 </tile>
 <tile id="1">
  <properties>
   <property name="solid" type="bool" value="true"/>
  </properties>
 </tile>
</tileset>
`);

// --- Maps ----------------------------------------------------------------------------------

const GRASS = 1, STONE = 2, OAK = 3, PINE = 4, TOWER = 6, PILLAR = 7, CRATE = 8;
const H = 0x80000000, V = 0x40000000;

/** Every cell of the map, grass with a stone now and then, as base64 zlib. */
function ground(w, h) {
  const gids = new Uint32Array(w * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) gids[y * w + x] = (x * 7 + y * 3) % 5 === 0 ? STONE : GRASS;
  return deflateSync(Buffer.from(gids.buffer)).toString("base64");
}

let nextId = 1;
/** A tile object: its gid, its bottom-left corner, and more attributes; 8 by 16 unless said. */
function obj(gid, x, y, more = {}) {
  const a = { id: nextId++, gid: gid >>> 0, x, y, width: 8, height: 16, ...more };
  return `  <object ${Object.entries(a).map(([k, v]) => `${k}="${v}"`).join(" ")}/>\n`;
}

function map(name, layers) {
  const w = 12, h = 8;
  writeFileSync(join(dir, name), head + `<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${w}" height="${h}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="9" nextobjectid="${nextId}">
 <tileset firstgid="1" source="../tall/ground.tsx"/>
 <tileset firstgid="3" source="../tall/trees.tsx"/>
 <tileset firstgid="6" source="../tall/big.tsx"/>
 <tileset firstgid="7" source="props.tsx"/>
 <layer id="1" name="ground" width="${w}" height="${h}">
  <data encoding="base64" compression="zlib">
   ${ground(w, h)}
  </data>
 </layer>
${layers}</map>
`);
}

// objects.tmx. Every object lies inside the map, so Tiled's picture is the map's size.
map("objects.tmx",
  ` <objectgroup id="2" name="props">\n` +
  obj(OAK, 8, 32, { name: "oak" }) +
  obj(OAK | H, 20, 32, { name: "across" }) +
  obj(OAK | V, 30, 32, { name: "down" }) +
  obj(PINE, 44, 32, { name: "pine" }) +                        // animated
  obj(OAK, 56, 40, { name: "quarter", rotation: 90 }) +        // lies to the right of its corner
  obj(OAK, 24, 56, { name: "back", rotation: 270 }) +          // lies to the left of it
  obj(OAK, 44, 48, { name: "upside", rotation: 180 }) +        // hangs below it
  obj(OAK | H, 4, 8, { name: "both", rotation: 90 }) +         // mirrored, then turned
  obj(OAK, 72, 40, { name: "big", width: 16, height: 32 }) +   // stretched to twice its size
  obj(TOWER, 80, 64, { name: "tower", width: 16, height: 24 }) +
  obj(PINE | H, 76, 52, { name: "behind" }) +                  // after the tower in the file, but its base is higher: behind it
  obj(OAK, 60, 64, { name: "hidden", visible: 0 }) +           // not drawn
  ` </objectgroup>\n` +
  ` <objectgroup id="3" name="filed" draworder="index">\n` +
  obj(OAK, 24, 64, { name: "first" }) +                        // lower, but first in the file: behind
  obj(PINE, 28, 60, { name: "second" }) +
  ` </objectgroup>\n`);

// pillars.tmx: an object layer for actors, y-sorted, with a pillar and a crate.
map("pillars.tmx",
  ` <objectgroup id="2" name="actors">\n  <properties>\n   <property name="ysort" type="bool" value="true"/>\n  </properties>\n` +
  obj(PILLAR, 40, 48, { name: "pillar" }) +
  obj(CRATE, 64, 48, { name: "crate" }) +
  ` </objectgroup>\n` +
  ` <objectgroup id="3" name="markers">\n  <properties>\n   <property name="draw" type="bool" value="false"/>\n  </properties>\n` +
  obj(OAK, 8, 48, { name: "left to the game" }) +
  ` </objectgroup>\n`);

const raster = (args) => execFileSync("tmxrasterizer", ["--no-smoothing", ...args], { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
raster([join(dir, "objects.tmx"), join(dir, "objects.png")]);
raster(["--advance-animations", "600", join(dir, "objects.tmx"), join(dir, "objects_600.png")]);
execFileSync("tiled", ["-e", join(dir, "make.js")], { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
const pillars = join(dir, "pillars.tmj");
writeFileSync(pillars, readFileSync(pillars, "utf8").replace('"props.tsx"', '"props.tsj"'));
console.log("wrote the tile-object fixture in", dir);
