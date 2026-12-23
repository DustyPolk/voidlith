// Writes the fixture for tests/tiled_tall.rs: tile pictures larger than
// the map's 8 by 8 cell, in tile layers. It writes the tile images, three tilesets and two
// maps, then has Tiled's own `tmxrasterizer` draw each map, so that the test compares the
// engine's picture with Tiled's.
//
//   tall.tmx    12 by 8 cells: tall, wide, flipped, overlapping and animated tiles.
//   border.tmx  264 by 264 cells, the same kinds of tiles round cell (256, 256), where four
//               chunks of 256 by 256 meet; border_edit.tmx, the same with two towers more.
//
// Run from anywhere: node tests/assets/tiled/tall/make.mjs (needs tmxrasterizer on PATH).
import { writeFileSync } from "node:fs";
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

// --- Tile images ---------------------------------------------------------------------------
// No colour is black, which is the engine's sky in the test, and every picture is lopsided
// so that a wrong flip shows.

png("ground.png", [
  "ggggggggssssssss",
  "gGggggggsSssssss",
  "ggggggGgssssSsss",
  "gggggggg.sssssss",
  "ggGggggg.sssssss",
  "gggggGggssssssSs",
  "gggggggggsSsssss",
  "ggggggggssssssss",
], { g: [52, 120, 60], G: [72, 150, 80], s: [120, 120, 132], S: [150, 150, 165] });

// Three trees of 8 by 16: an oak with a red mark, a pine with a yellow one, and an autumn oak
// (the pine's second animation frame).
png("trees.png", [
  "..LLLL.....PP.....OOOO..",
  ".LrLLLL....PP....OOOOOO.",
  "LLLLLLLL..PPPP..OOOOOOOO",
  "LLLLLLLL..PPyP..OOOrOOOO",
  "LLLLlLLL.PPPPPP.OOOOOOOO",
  "LLLLLLLL.PPPPPP.OOOOOOO.",
  ".LLLLLL.PPPPPPPPOOOOOOOO",
  "..LLLL..PPPPPPPP.OOOOOO.",
  "...tt......tt.....tt....",
  "...tt......tt.....tt....",
  "...tT......tt.....tT....",
  "...tt......tT.....tt....",
  "...tt......tt.....tt....",
  "..tttt....tttt...tttt...",
  "..tttt....tttt...tttt...",
  ".tttttt..tttttt.tttttt..",
], { L: [40, 160, 70], l: [90, 200, 110], r: [220, 50, 50], P: [30, 110, 150], y: [230, 210, 60], O: [210, 130, 40], t: [120, 72, 36], T: [160, 100, 56] });

// A tower of 16 by 24, two cells wide and three high, clear down its left column and its
// top-left corner, with a lit window and a mark at its top right.
png("big.png", [
  "...........bbbbm",
  "...........bbbbb",
  "......bbbbbbbbbb",
  ".bbbbbbbbbbbbbbb",
  ".bbbbbbbbbbbbbbb",
  ".bbwwwbbbbbbbbbb",
  ".bbwwwbbbbbbbbbb",
  ".bbwwwbbbbbbbbbb",
  ".bbbbbbbbbbbbbbb",
  ".bBBBBBBBBBBBBBb",
  ".bbbbbbbbbbbbbbb",
  ".bbbbbbbbbbwwbbb",
  ".bbbbbbbbbbwwbbb",
  ".bbbbbbbbbbbbbbb",
  ".bBBBBBBBBBBBBBb",
  ".bbbbbbbbbbbbbbb",
  ".bbbbbbbbbbbbbbb",
  ".bbbbbbbbbbbbbbb",
  ".bbbbbbbbbbbbbbb",
  ".bBBBBBBBBBBBBBb",
  ".bbbbbbdddbbbbbb",
  ".bbbbbbdddbbbbbb",
  ".bbbbbbdddbbbbbb",
  ".bbbbbbdddbbbbbb",
], { b: [150, 140, 118], B: [118, 110, 92], w: [250, 230, 120], m: [200, 60, 180], d: [90, 60, 40] });

// --- Tilesets ------------------------------------------------------------------------------

const head = `<?xml version="1.0" encoding="UTF-8"?>\n`;
writeFileSync(join(dir, "ground.tsx"), head + `<tileset version="1.10" tiledversion="1.12.2" name="ground" tilewidth="8" tileheight="8" tilecount="2" columns="2">
 <image source="ground.png" width="16" height="8"/>
</tileset>
`);
// The pine (tile 1) is animated: itself, then the autumn oak.
writeFileSync(join(dir, "trees.tsx"), head + `<tileset version="1.10" tiledversion="1.12.2" name="trees" tilewidth="8" tileheight="16" tilecount="3" columns="3">
 <image source="trees.png" width="24" height="16"/>
 <tile id="1">
  <animation>
   <frame tileid="1" duration="500"/>
   <frame tileid="2" duration="500"/>
  </animation>
 </tile>
</tileset>
`);
writeFileSync(join(dir, "big.tsx"), head + `<tileset version="1.10" tiledversion="1.12.2" name="big" tilewidth="16" tileheight="24" tilecount="1" columns="1">
 <image source="big.png" width="16" height="24"/>
</tileset>
`);

// --- Maps ----------------------------------------------------------------------------------

const GRASS = 1, STONE = 2, OAK = 3, PINE = 4, TOWER = 6;
const H = 0x80000000, V = 0x40000000, D = 0x20000000;

/** A map of `w` by `h` cells with a ground layer and a layer of things, each given as a
 * list of [x, y, gid]; layer data in base64 compressed with zlib, as Tiled saves it. */
function map(name, w, h, ground, things) {
  const layer = (id, lname, cells) => {
    const gids = new Uint32Array(w * h);
    for (const [x, y, gid] of cells) gids[y * w + x] = gid >>> 0;
    const data = deflateSync(Buffer.from(gids.buffer)).toString("base64");
    return ` <layer id="${id}" name="${lname}" width="${w}" height="${h}">\n  <data encoding="base64" compression="zlib">\n   ${data}\n  </data>\n </layer>\n`;
  };
  writeFileSync(join(dir, name), head + `<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${w}" height="${h}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="3" nextobjectid="1">
 <tileset firstgid="1" source="ground.tsx"/>
 <tileset firstgid="3" source="trees.tsx"/>
 <tileset firstgid="6" source="big.tsx"/>
${layer(1, "ground", ground)}${layer(2, "things", things)}</map>
`);
}

/** Every cell of a rectangle, grass with a stone now and then. */
const field = (x0, y0, w, h) => {
  const out = [];
  for (let y = y0; y < y0 + h; y++) for (let x = x0; x < x0 + w; x++) out.push([x, y, (x * 7 + y * 3) % 5 === 0 ? STONE : GRASS]);
  return out;
};

// tall.tmx: nothing reaches above row 0, so Tiled's picture is the map's size.
map("tall.tmx", 12, 8, field(0, 0, 12, 8), [
  [1, 3, OAK],             // an oak, and below it a pine, whose top hides the oak's trunk
  [1, 4, PINE],
  [3, 3, PINE],            // an animated pine
  [4, 6, OAK | H],         // flipped across, flipped down, and on its side (16 by 8)
  [5, 6, OAK | V],
  [6, 6, OAK | D],
  [7, 6, OAK],             // drawn after the oak on its side, so in front of the part over it
  [10, 4, OAK],            // behind the tower, a row above its base
  [9, 5, TOWER],           // two cells wide and three high
  [10, 5, PINE | H],       // in its row, after it, so in front of it
  [0, 7, OAK],
  [1, 7, TOWER | D | H],   // turned a quarter clockwise: 24 by 16
  [5, 2, TOWER | V],
  [7, 3, OAK | D | V],     // turned a quarter anticlockwise
]);

// border.tmx: chunks are 256 cells on a side, so (256, 256) is where four meet.
const border = [
  [255, 256, TOWER],       // over all four chunks
  [256, 256, OAK],         // after the tower in its row: in front of it
  [256, 255, PINE],        // a row above the tower's base, in the next chunk: behind it
  [255, 257, PINE | V],    // below the tower: in front of it
  [255, 250, OAK | D],     // on its side across the border between left and right
  [250, 256, OAK],         // across the border between top and bottom
  [251, 256, TOWER | H],
  [259, 256, PINE],
  [258, 258, TOWER | D],
];
map("border.tmx", 264, 264, field(244, 244, 20, 20), border);
// border_edit.tmx: border.tmx after the test's `set_cell`s, two towers that reach over a
// border between chunks from below it and from left of it.
map("border_edit.tmx", 264, 264, field(244, 244, 20, 20), [...border, [261, 256, TOWER], [255, 261, TOWER | H]]);

for (const name of ["tall", "border", "border_edit"]) {
  execFileSync("tmxrasterizer", [join(dir, `${name}.tmx`), join(dir, `${name}.png`)], { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
}
console.log("wrote the tall-tile fixture in", dir);
