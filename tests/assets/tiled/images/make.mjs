// Writes the fixture for tests/tiled_images.rs: image layers and tint
// colours, which the engine draws as Tiled does. It writes three pictures and the maps, then has
// Tiled's own `tmxrasterizer` draw images.tmx, so that the test compares the engine's picture
// with Tiled's.
//
//   images.tmx    16 by 12 cells of 8 pixels: a tinted sky, tinted hills that repeat along x,
//                 a tile layer tinted inside a tinted group, and a tinted object layer of
//                 tile objects. images.png is Tiled's picture of it.
//   strip.tmx     the hills alone, repeating along x only, a strip with sky clear above it.
//   column.tmx    the sky alone, repeating along y only.
//   both.tmx      the sky alone, repeating along both axes.
//   parallax.tmx  the hills alone, once, with parallaxx 0.5.
//   opacity.tmx   hills at opacity 0.5 and a tint, beside the same hills hidden.
//   wide.tmx      an image layer 4,096 pixels wide, wider than a test atlas page, over a
//                 ground layer.
//   tinted.tmx    images.tmx without its image layers.
//   unreadable.tmx  an image layer whose picture is missing and one whose picture is a
//                 JPEG, over a ground layer.
//
// The *.39ae00b1.vlsave files are not written here: they are World Saves of strip.tmx and
// tinted.tmx that the engine made at commit 39ae00b1, before image layers and tints.
//
// Then make.js has Tiled save images.tmx as images.tmj. The ground and the trees are item
// 73b2's (tests/assets/tiled/tall). No colour of the sky and the hills is black.
//
// Run from anywhere: node tests/assets/tiled/images/make.mjs (needs tmxrasterizer and tiled
// on PATH).
import { writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { execFileSync } from "node:child_process";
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
function png(name, w, h, at) {
  const raw = Buffer.alloc((w * 4 + 1) * h);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const [r, g, b, a = 255] = at(x, y);
      [r, g, b, a].forEach((v, i) => (raw[y * (w * 4 + 1) + 1 + x * 4 + i] = v));
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr.set([8, 6, 0, 0, 0], 8);
  const sig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  writeFileSync(join(dir, name), Buffer.concat([sig, chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]));
}

png("sky.png", 128, 56, (x, y) => {
  const cloud = x >= 20 && x < 44 && y >= 10 && y < 18;
  if (cloud) return [235, 240, 250];
  const band = Math.floor(y / 8);
  return [60 + band * 18, 110 + band * 14, 190 + band * 6];
});
png("hills.png", 32, 24, (x, y) => {
  const top = 6 + Math.round(10 * Math.sin((x / 32) * Math.PI));
  if (y < top) return [0, 0, 0, 0];
  return (x + y) % 5 === 0 ? [60, 130, 50] : [90, 170, 70];
});
png("wide.png", 4096, 8, (x, y) => [200 - (x % 64), 120 + (y * 8), 60 + (x % 32)]);

const head = `<?xml version="1.0" encoding="UTF-8"?>\n`;
const OAK = 3, PINE = 4, GRASS = 1, STONE = 2;
const W = 16, H = 12;

function ground(from) {
  const rows = [];
  for (let y = 0; y < H; y++) {
    const row = [];
    for (let x = 0; x < W; x++) row.push(y < from ? 0 : (x * 7 + y * 3) % 5 === 0 ? STONE : GRASS);
    rows.push(row.join(","));
  }
  return rows.join(",\n");
}

function map(name, layers) {
  writeFileSync(join(dir, name), head + `<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${W}" height="${H}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="20" nextobjectid="10">
 <tileset firstgid="1" source="../tall/ground.tsx"/>
 <tileset firstgid="3" source="../tall/trees.tsx"/>
${layers}</map>
`);
}
// Tiled reads an image layer's offsety only when its offsetx is written too, so both are.
const image = (id, name, source, w, h, attrs = "", [ox, oy] = [0, 0]) =>
  ` <imagelayer id="${id}" name="${name}" offsetx="${ox}" offsety="${oy}"${attrs}>\n  <image source="${source}" width="${w}" height="${h}"/>\n </imagelayer>\n`;
const tiles = (id, name, from, attrs = "") =>
  ` <layer id="${id}" name="${name}" width="${W}" height="${H}"${attrs}>\n  <data encoding="csv">\n${ground(from)}\n</data>\n </layer>\n`;
const obj = (id, gid, x, y, name) => `  <object id="${id}" name="${name}" gid="${gid}" x="${x}" y="${y}" width="8" height="16"/>\n`;

const tinted =
  ` <group id="3" name="dusk" tintcolor="#80ffff">\n` + tiles(4, "ground", 8, ` tintcolor="#ff8080"`) + ` </group>\n` +
  ` <objectgroup id="5" name="props" tintcolor="#8080ff">\n` +
  obj(1, OAK, 8, 32, "oak") + obj(2, PINE, 40, 40, "pine") + obj(3, OAK, 88, 36, "far") +
  ` </objectgroup>\n`;
map("images.tmx",
  image(1, "sky", "sky.png", 128, 56, ` tintcolor="#ffe0c0"`) +
  image(2, "hills", "hills.png", 32, 24, ` repeatx="1" tintcolor="#c0ffc0"`, [0, 40]) +
  tinted);
map("tinted.tmx", tinted);

map("strip.tmx", image(1, "strip", "hills.png", 32, 24, ` repeatx="1"`, [0, 40]));
map("column.tmx", image(1, "column", "sky.png", 128, 56, ` repeaty="1"`, [40, 0]));
map("both.tmx", image(1, "both", "sky.png", 128, 56, ` repeatx="1" repeaty="1"`, [4, 6]));
map("parallax.tmx", image(1, "far", "hills.png", 32, 24, ` parallaxx="0.5"`, [64, 40]));
map("opacity.tmx",
  image(1, "faint", "hills.png", 32, 24, ` opacity="0.5" tintcolor="#ff8080"`, [0, 8]) +
  image(2, "hidden", "hills.png", 32, 24, ` visible="0"`, [0, 48]));
map("wide.tmx", image(1, "wide", "wide.png", 4096, 8, ``, [0, 8]) + tiles(2, "ground", 8));
writeFileSync(join(dir, "photo.jpg"), Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0, 16, ..."JFIF\0".split("").map((c) => c.charCodeAt(0)), 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xff, 0xd9]));
map("unreadable.tmx",
  image(1, "missing", "nothere.png", 32, 32) +
  image(2, "photo", "photo.jpg", 32, 32) +
  tiles(3, "ground", 8));

execFileSync("tmxrasterizer", ["--no-smoothing", join(dir, "images.tmx"), join(dir, "images.png")], { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
execFileSync("tiled", ["-e", join(dir, "make.js")], { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
console.log("wrote the image-layer fixture in", dir);
