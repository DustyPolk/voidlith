// Writes the new-map templates for a game and their starter
// tileset:
//
//   starter.png    sixteen 8×8 tiles, drawn below as text, in the colours of the
//                  starter palette.
//   starter.tsj    the tileset: each tile of the project's class `tile`, with `solid` set
//                  on the ones that block and `emissive` on the ones that glow.
//   side_room.tmj  a side-view room: a back wall, the solid ground, decor, a player, two
//                  slimes and a bat, three lamps that light it, a door at each end that
//                  leads to the other, and crystals that hum.
//   top_room.tmj   a top-down room: the map property `view` is `top`; a
//                  walled hall seen from above with a rug, a partition, shelves, crates and
//                  barrels, a player, torches that light it, two doorways in the north wall
//                  that lead to each other, and crystals that hum.
//   crystal_hum.wav  the crystals' hum: two seconds that loop without a seam.
//
// The tileset and the map are written here as Tiled writes XML, then Tiled itself, with the
// engine's project loaded, saves them as JSON (make.js). Run from anywhere:
//   node assets/tiled/templates/make.mjs      (needs tiled on PATH)
import { writeFileSync, rmSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = dirname(fileURLToPath(import.meta.url));
const project = join(dir, "../voidlith.tiled-project");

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

// --- The tiles -----------------------------------------------------------------------------

// The colours, from the starter palette. `.` is clear.
const colour = {
  K: 0x0b0d1a, k: 0x1b1f33, n: 0x2d3350, g: 0x495273, G: 0x6d7a99, s: 0x9aa7bf,
  b: 0x1f1410, c: 0x3b2418, d: 0x5c3a22, e: 0x855a32, f: 0xb0834a, F: 0xd9b877,
  1: 0x10291c, 2: 0x1e4a2a, 3: 0x2f7336, 4: 0x58a23f, 5: 0x9bd14f,
  R: 0x4a0f16, r: 0x8f1d1d, O: 0xd1401f, y: 0xf9b83a, Y: 0xfdf07a, W: 0xffffff,
  u: 0x24509a, U: 0x3a86d6, v: 0x6fc3f0, V: 0xb5ecf7, m: 0x2a1640, p: 0x5a2a73, P: 0x9b4bb0, q: 0xe08ad8,
};

// Each tile: its name (for the reader of this file), what the engine reads from it, its pixels.
const tiles = [
  ["ground", { solid: true }, ["54545545", "34443434", "3d33ed33", "deddedde", "dcdeddcd", "ddcdddec", "cdddcdde", "dcddedcd"]],
  ["dirt", { solid: true }, ["dcddedcd", "ddcdddec", "edddcdde", "dcdeddcd", "ddddcded", "cdedddcd", "dddcdedd", "dedddcdd"]],
  ["rock", { solid: true }, ["sGGGGGGg", "GGgGGGgn", "GgGGGGGn", "GGGGgGGn", "gGGGGGgn", "GGGgGGGn", "GGGGGgGn", "gnnnnnnk"]],
  ["brick", { solid: true }, ["OOOROOOO", "rrrRrrrr", "rrrRrrrr", "RRRRRRRR", "OOOOOOOR", "rrrrrrrR", "rrrrrrrR", "RRRRRRRR"]],
  ["plank", { solid: true }, ["FFFFFFFF", "fefffeff", "cccccccc", "........", "........", "........", "........", "........"]],
  ["crate", { solid: true }, ["cccccccc", "cFeeeeFc", "ceFeeFec", "ceeFFeec", "ceeFFeec", "ceFeeFec", "cFeeeeFc", "cccccccc"]],
  ["wall", {}, ["knnnknnn", "nnknnnkn", "kkkkkkkk", "nnnknnnn", "nknnnknn", "kkkkkkkk", "nnnnnknn", "knnnnnnk"]],
  ["wall, dark", {}, ["Kkkkkkkk", "kkKkkkKk", "KKKKKKKK", "kkkKkkkk", "kKkkkKkk", "KKKKKKKK", "kkkkkKkk", "KkkkkkkK"]],
  ["crystal", { emissive: 1 }, ["........", "...q....", "..qP..q.", "..PPq.P.", ".qPpP.P.", ".PPpPqp.", "pPppPPp.", "mmmmmmmm"]],
  ["lantern", { emissive: 1 }, ["...k....", "...k....", "..kkk...", ".kyYyk..", ".kYWYk..", ".kyYyk..", "..kkk...", "........"]],
  ["window", { emissive: 0.6 }, ["knnnnnnk", "nVvvkvVn", "nvvUkUvn", "nkkkkkkn", "nvUUkUUn", "nUuukuun", "nnnnnnnn", "kkkkkkkk"]],
  ["grass", {}, ["........", "........", "........", "........", "..4...5.", ".4.4.45.", "3434.434", "34343434"]],
  ["chain", {}, ["...g....", "..g.g...", "...g....", "..g.g...", "...g....", "..g.g...", "...g....", "..g.g..."]],
  ["vine", {}, ["...3....", "...23...", "..3.2...", "..2.3...", "...32...", "....3...", "...24...", "...3...."]],
  ["pillar", {}, [".nGGGgn.", ".nGsGgn.", ".nGsGgn.", ".nGsGgn.", ".nGsGgn.", ".nGsGgn.", ".nGsGgn.", ".nGGGgn."]],
  ["rock, mossy", { solid: true }, ["45454545", "3G4GG3Gg", "GgGGGGGn", "GGGGgGGn", "gGGGGGgn", "GGGgGGGn", "GGGGGgGn", "gnnnnnnk"]],
  ["door, top", {}, ["..gssg..", ".gGkkGg.", "gGkKKkGg", "GkKKKKkG", "GkKKKKkG", "gkKKKKkg", "GkKKKKkG", "GkKKKKkG"]],
  ["door", {}, ["GkKKKKkG", "gkKKKKkg", "GkKKKKkG", "GkKKKKkG", "GkKKKKkG", "gkKKKKkg", "GkKKKKkG", "GkKKKKkG"]],
  ["flagstone", {}, ["gggggggn", "gGggggGn", "ggggGggn", "nnnnnnnn", "ggnggGgg", "gGgnggGg", "gggnggGg", "nnnnnnnn"]],
  ["flagstone, worn", {}, ["ggkgggGn", "gGgggggn", "gggGgkgn", "nnnnnnnn", "gGnggggg", "gggnggkg", "ggGnggGg", "nnnnnnnn"]],
  ["floorboard", {}, ["eeeeeeec", "effeffec", "eeeeeeec", "cccccccc", "eeeceeee", "efeeeffe", "eeeceeee", "cccccccc"]],
  ["rug", {}, ["rrrrrrrr", "rRrrrrRr", "rrrOrrrr", "rrrrrrrr", "rrrrOrrr", "rRrrrrRr", "rrrrrrrr", "rrOrrrrr"]],
  ["wall, top", { solid: true }, ["sGGGGGGs", "GGGGGGGG", "GGsGGGGG", "GGGGGGsG", "GGGGGGGG", "GsGGGGGG", "GGGGGsGG", "gGGGGGGg"]],
  ["wall, face", { solid: true }, ["gGGGGGGg", "nnknnnkn", "nnknnnkn", "kkkkkkkk", "nknnnknn", "nknnnknn", "kkkkkkkk", "KKKKKKKK"]],
  ["barrel", { solid: true }, ["..cddc..", ".cdeedc.", "cdeFFedc", "deFFFFed", "deFFFFed", "cdeFFedc", ".cdeedc.", "..cddc.."]],
  ["bookshelf", { solid: true }, ["cccccccc", "cOyvOUyc", "cRrRrRRc", "cccccccc", "cUyOvyOc", "cRrRRrRc", "cccccccc", "bbbbbbbb"]],
  ["torch", { emissive: 1 }, ["...yy...", "..yYYy..", "..yYYy..", "...yy...", "...dd...", "...dd...", "...dd...", "...cc..."]],
];
const id = Object.fromEntries(tiles.map(([name], i) => [name, i]));

const COLUMNS = 8;
const [IW, IH] = [COLUMNS * 8, Math.ceil(tiles.length / COLUMNS) * 8];
const rgba = Buffer.alloc(IW * IH * 4);
tiles.forEach(([name, , rows], i) => {
  if (rows.length !== 8 || rows.some((r) => r.length !== 8)) throw new Error(`tile ${name} is not 8×8`);
  rows.forEach((row, y) =>
    [...row].forEach((ch, x) => {
      if (ch === ".") return;
      const c = colour[ch];
      if (c === undefined) throw new Error(`tile ${name}: no colour '${ch}'`);
      rgba.set([c >> 16, (c >> 8) & 0xff, c & 0xff, 255], ((Math.floor(i / COLUMNS) * 8 + y) * IW + (i % COLUMNS) * 8 + x) * 4);
    }),
  );
});
writeFileSync(join(dir, "starter.png"), png(IW, IH, rgba));

const prop = (name, value) => `    <property name="${name}" type="${typeof value === "boolean" ? "bool" : "float"}" value="${value}"/>`;
const tsx = `<?xml version="1.0" encoding="UTF-8"?>
<tileset version="1.10" tiledversion="1.12.2" name="starter" tilewidth="8" tileheight="8" tilecount="${tiles.length}" columns="${COLUMNS}">
 <image source="starter.png" width="${IW}" height="${IH}"/>
${tiles
  .map(([, props], i) => {
    const list = Object.entries(props);
    return list.length ? ` <tile id="${i}" type="tile">\n  <properties>\n${list.map(([k, v]) => prop(k, v)).join("\n")}\n  </properties>\n </tile>` : ` <tile id="${i}" type="tile"/>`;
  })
  .join("\n")}
</tileset>
`;
writeFileSync(join(dir, "starter_source.tsx"), tsx);

// --- The side-view room --------------------------------------------------------------------

const [W, H] = [60, 24];
const grid = () => Array.from({ length: H }, () => Array(W).fill(null));
const fill = (g, x0, y0, x1, y1, tile) => {
  for (let y = y0; y <= y1; y++) for (let x = x0; x <= x1; x++) g[y][x] = tile;
};

// The back wall, darker in a slow wave, with windows and two pillars.
const back = grid();
for (let y = 2; y < 21; y++) for (let x = 2; x < 58; x++) back[y][x] = (x * 7 + y * 3) % 11 < 3 ? "wall, dark" : "wall";
for (const [x, y] of [[7, 6], [8, 6], [27, 5], [28, 5], [45, 7], [46, 7]]) back[y][x] = "window";
for (const x of [16, 38]) fill(back, x, 2, x, 20, "pillar");

// The solid ground: a ceiling, two walls and a floor; a ledge, platforms, crates, a brick column.
const ground = grid();
fill(ground, 0, 0, W - 1, 1, "rock");
fill(ground, 0, 0, 1, H - 1, "rock");
fill(ground, W - 2, 0, W - 1, H - 1, "rock");
fill(ground, 2, 21, W - 3, 21, "ground");
fill(ground, 2, 22, W - 3, H - 1, "dirt");
// Each step up is at most three cells, which the player's jump clears.
fill(ground, 20, 19, 27, 20, "rock");
fill(ground, 20, 18, 27, 18, "rock, mossy");
fill(ground, 10, 17, 14, 17, "plank");
fill(ground, 30, 15, 35, 15, "plank");
fill(ground, 39, 13, 44, 13, "plank");
fill(ground, 6, 20, 7, 20, "crate");
ground[19][7] = "crate";
fill(ground, 48, 15, 49, 20, "brick");

// Decor in front of the wall: grass, crystals, lanterns on chains, vines.
const decor = grid();
for (const x of [4, 9, 13, 18, 31, 34, 41, 53, 55]) decor[20][x] = "grass";
for (const [x, y] of [[22, 17], [26, 17], [52, 20]]) decor[y][x] = "crystal";
for (const x of [12, 32, 52]) {
  decor[2][x] = "chain";
  decor[3][x] = "lantern";
}
for (const [x, len] of [[24, 3], [43, 2]]) for (let y = 2; y < 2 + len; y++) decor[y][x] = "vine";
// A doorway at each end, three cells tall, standing on the floor.
for (const x of [2, W - 3]) {
  decor[18][x] = "door, top";
  decor[19][x] = decor[20][x] = "door";
}

const csv = (g) => g.map((row) => row.map((t) => (t === null ? 0 : id[t] + 1)).join(",")).join(",\n");
const layer = (n, name, g, w = W, h = H) =>
  ` <layer id="${n}" name="${name}" class="tile_layer" width="${w}" height="${h}">\n  <data encoding="csv">\n${csv(g)}\n</data>\n </layer>`;

const text = (name, value) => `    <property name="${name}" value="${value}"/>`;
const typed = (name, type, value) => `    <property name="${name}" type="${type}" value="${value}"/>`;
const object = (n, name, cls, x, y, w, h, props, shape = "") =>
  `  <object id="${n}" name="${name}" type="${cls}" x="${x}" y="${y}"${w ? ` width="${w}" height="${h}"` : ""}>\n` +
  (props.length ? `   <properties>\n${props.map((p) => " " + p).join("\n")}\n   </properties>\n` : "") +
  (shape ? `   ${shape}\n` : "") +
  `  </object>`;
const enemy = (n, name, kind, x, y) => object(n, name, "spawn", x, y, 8, 8, [text("behaviour", kind), text("sheet", kind), text("tags", "enemy")]);
const lamp = (n, x) =>
  object(n, `lamp ${n - 4}`, "light", x * 8 + 4, 3 * 8 + 5, 0, 0, [typed("color", "color", "#fff9b83a"), typed("intensity", "float", 1.4), typed("radius", "float", 80)], "<point/>");
// A door leads to the object named by `to` in the map named by `map`; with no `map`, in this
// one. These two lead to each other: copy the map and set `map` to lead to the copy.
const door = (n, name, x, to) => object(n, name, "door", x * 8, 18 * 8, 8, 24, [text("to", to)]);
const objects = [
  object(1, "player", "player", 3 * 8, 21 * 8 - 16, 8, 16, []),
  enemy(2, "slime", "slime", 31 * 8, 21 * 8 - 8),
  enemy(3, "slime on the ledge", "slime", 24 * 8, 18 * 8 - 8),
  enemy(4, "bat", "bat", 44 * 8, 8 * 8),
  lamp(5, 12),
  lamp(6, 32),
  lamp(7, 52),
  door(8, "west door", 2, "east door"),
  door(9, "east door", W - 3, "west door"),
  object(10, "crystal hum", "sound", 22 * 8, 16 * 8, 5 * 8, 16, [typed("file", "file", "crystal_hum.wav"), typed("volume", "float", 0.5)]),
];

const tmx = `<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${W}" height="${H}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="5" nextobjectid="${objects.length + 1}">
 <tileset firstgid="1" source="starter.tsj"/>
${layer(1, "back", back)}
${layer(2, "ground", ground)}
${layer(3, "decor", decor)}
 <objectgroup id="4" name="things" class="object_layer">
${objects.join("\n")}
 </objectgroup>
</map>
`;
writeFileSync(join(dir, "side_room_source.tmx"), tmx);

// --- The top-down room ---------------------------------------------------------------------

// Seen from above, a wall shows its top, and its face only on the side that faces south. The
// map property `view` says it is seen from above.
const [TW, TH] = [48, 30];
const topGrid = () => Array.from({ length: TH }, () => Array(TW).fill(null));
const topFill = (g, x0, y0, x1, y1, tile) => {
  for (let y = y0; y <= y1; y++) for (let x = x0; x <= x1; x++) g[y][x] = tile;
};

// The floor: flagstones, worn where people walk, and a rug on the boards under the crystals.
const floor = topGrid();
for (let y = 3; y < 28; y++) for (let x = 2; x < TW - 2; x++) floor[y][x] = (x * 5 + y * 3) % 7 < 2 ? "flagstone, worn" : "flagstone";
topFill(floor, 17, 17, 30, 23, "floorboard");
topFill(floor, 19, 18, 28, 22, "rug");

// The walls, all solid: the outer ring, a partition with a gap to walk through, a pillar, and
// bookshelves, crates and barrels. Each wall shows a face on its south side.
const walls = topGrid();
topFill(walls, 0, 0, TW - 1, 1, "wall, top");
topFill(walls, 0, 2, TW - 1, 2, "wall, face");
topFill(walls, 0, 2, 1, TH - 1, "wall, top");
topFill(walls, TW - 2, 2, TW - 1, TH - 1, "wall, top");
topFill(walls, 0, 28, TW - 1, TH - 1, "wall, top");
topFill(walls, 2, 12, 20, 13, "wall, top");
topFill(walls, 2, 14, 20, 14, "wall, face");
topFill(walls, 26, 12, 45, 13, "wall, top");
topFill(walls, 26, 14, 45, 14, "wall, face");
topFill(walls, 11, 7, 12, 8, "wall, top");
topFill(walls, 11, 9, 12, 9, "wall, face");
topFill(walls, 7, 3, 10, 3, "bookshelf");
topFill(walls, 33, 3, 35, 3, "bookshelf");
topFill(walls, 38, 18, 39, 19, "crate");
walls[19][40] = "crate";
topFill(walls, 6, 24, 7, 24, "barrel");
walls[23][6] = "barrel";
// A doorway in the north wall, one cell wide and one tall, at each end.
for (const x of [5, 42]) walls[2][x] = null;

// In front of the floor, behind the player: torches on the north wall, doorways, crystals.
const things = topGrid();
for (const x of [14, 24, 36]) things[2][x] = "torch";
for (const x of [5, 42]) things[2][x] = "door";
for (const [x, y] of [[21, 20], [26, 20], [8, 8]]) things[y][x] = "crystal";

const torchLight = (n, x) =>
  object(n, `torch ${n - 1}`, "light", x * 8 + 4, 3 * 8 + 2, 0, 0, [typed("color", "color", "#fff9b83a"), typed("intensity", "float", 1.4), typed("radius", "float", 80)], "<point/>");
// A door in the north wall: its object is the doorway's cell, and the player arrives at the
// middle of its bottom edge, inside the doorway, and walks south out of it.
const topDoor = (n, name, x, to) => object(n, name, "door", x * 8, 2 * 8, 8, 8, [text("to", to)]);
const topObjects = [
  object(1, "player", "player", 23 * 8, 24 * 8, 8, 8, [text("behaviour", "topdown_player")]),
  torchLight(2, 14),
  torchLight(3, 24),
  torchLight(4, 36),
  topDoor(5, "west door", 5, "east door"),
  topDoor(6, "east door", 42, "west door"),
  object(7, "crystal hum", "sound", 21 * 8, 19 * 8, 6 * 8, 16, [typed("file", "file", "crystal_hum.wav"), typed("volume", "float", 0.5)]),
];

const topTmx = `<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${TW}" height="${TH}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="5" nextobjectid="${topObjects.length + 1}">
 <properties>
  <property name="view" type="string" propertytype="map_view" value="top"/>
 </properties>
 <tileset firstgid="1" source="starter.tsj"/>
${layer(1, "floor", floor, TW, TH)}
${layer(2, "walls", walls, TW, TH)}
${layer(3, "things", things, TW, TH)}
 <objectgroup id="4" name="objects" class="object_layer">
${topObjects.join("\n")}
 </objectgroup>
</map>
`;
writeFileSync(join(dir, "top_room_source.tmx"), topTmx);

// --- The crystals' hum -----------------------------------------------------------------------

// Two tones a fifth apart that swell three times in two seconds. Every frequency fits a whole
// number of times into the length, so the end runs on into the start.
const RATE = 22050;
const frames = RATE * 2;
const wav = Buffer.alloc(44 + frames * 2);
wav.write("RIFF", 0);
wav.writeUInt32LE(36 + frames * 2, 4);
wav.write("WAVEfmt ", 8);
wav.writeUInt32LE(16, 16);
wav.writeUInt16LE(1, 20);
wav.writeUInt16LE(1, 22);
wav.writeUInt32LE(RATE, 24);
wav.writeUInt32LE(RATE * 2, 28);
wav.writeUInt16LE(2, 32);
wav.writeUInt16LE(16, 34);
wav.write("data", 36);
wav.writeUInt32LE(frames * 2, 40);
for (let i = 0; i < frames; i++) {
  const t = i / RATE;
  const swell = 0.6 + 0.4 * Math.sin(2 * Math.PI * 1.5 * t);
  const tone = 0.6 * Math.sin(2 * Math.PI * 523 * t) + 0.3 * Math.sin(2 * Math.PI * 784 * t) + 0.1 * Math.sin(2 * Math.PI * 1046 * t);
  wav.writeInt16LE(Math.round(0.35 * swell * tone * 32767), 44 + i * 2);
}
writeFileSync(join(dir, "crystal_hum.wav"), wav);

const tiled = (...args) => execFileSync("tiled", args, { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
tiled("--project", project, "-e", join(dir, "make.js"));
for (const f of ["starter_source.tsx", "side_room_source.tmx", "top_room_source.tmx"]) rmSync(join(dir, f));
