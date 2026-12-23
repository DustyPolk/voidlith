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

const colours = [[200, 60, 60], [60, 160, 70], [60, 90, 200], [220, 200, 60], [150, 70, 180]];
const tiles = Buffer.alloc(40 * 8 * 4);
for (let y = 0; y < 8; y++) {
  for (let x = 0; x < 40; x++) tiles.set([...colours[x >> 3], 255], (y * 40 + x) * 4);
}
writeFileSync(join(dir, "tiles.png"), png(40, 8, tiles));

const [W, H] = [8, 6];
const map = (tile) =>
  JSON.stringify(
    {
      compressionlevel: -1,
      height: H,
      infinite: false,
      layers: [{ data: Array(W * H).fill(tile), height: H, id: 1, name: "ground", opacity: 1, type: "tilelayer", visible: true, width: W, x: 0, y: 0 }],
      nextlayerid: 2,
      nextobjectid: 1,
      orientation: "orthogonal",
      renderorder: "right-down",
      tileheight: 8,
      tilesets: [{ columns: 5, firstgid: 1, image: "tiles.png", imageheight: 8, imagewidth: 40, margin: 0, name: "tiles", spacing: 0, tilecount: 5, tileheight: 8, tilewidth: 8 }],
      tilewidth: 8,
      type: "map",
      version: "1.10",
      width: W,
    },
    null,
    1,
  ) + "\n";
for (const [name, tile] of [["map_0_0", 1], ["map_1_0", 2], ["map_0_1", 3], ["map_1_1", 4], ["map_-1_0", 5]]) {
  writeFileSync(join(dir, `${name}.tmj`), map(tile));
}

const pattern = { regexp: "map_(\\d+)_(\\d+)\\.tmj", multiplierX: 64, multiplierY: 48 };
const world = (extra) => JSON.stringify({ ...extra, onlyShowAdjacentMaps: false, patterns: [pattern], type: "world" }, null, 4) + "\n";
writeFileSync(join(dir, "grid.world"), world({}));
writeFileSync(join(dir, "mixed.world"), world({ maps: [{ fileName: "map_1_0.tmj", height: 48, width: 64, x: 200, y: 100 }] }));

const [SW, SH] = [20, 15];
const streamMap = (col, row) => {
  const point = (id, name, cls, x, y) => ({ id, name, type: cls, class: cls, x, y, width: 0, height: 0, rotation: 0, visible: true, point: true });
  const objects = [point(1, `npc_${col}_${row}`, "spawn", 80, 60)];
  if (col === 0 && row === 0) objects.push(point(2, "start", "entry", 20, 60));
  if (col === 3 && row === 3) objects.push(point(3, "far", "entry", 80, 100));
  return (
    JSON.stringify(
      {
        compressionlevel: -1,
        height: SH,
        infinite: false,
        layers: [
          { data: Array(SW * SH).fill(((col + row * 2) % 5) + 1), height: SH, id: 1, name: "ground", opacity: 1, type: "tilelayer", visible: true, width: SW, x: 0, y: 0 },
          { draworder: "topdown", id: 2, name: "things", objects, opacity: 1, type: "objectgroup", visible: true, x: 0, y: 0 },
        ],
        nextlayerid: 3,
        nextobjectid: 4,
        orientation: "orthogonal",
        renderorder: "right-down",
        tileheight: 8,
        tilesets: [{ columns: 5, firstgid: 1, image: "tiles.png", imageheight: 8, imagewidth: 40, margin: 0, name: "tiles", spacing: 0, tilecount: 5, tileheight: 8, tilewidth: 8 }],
        tilewidth: 8,
        type: "map",
        version: "1.10",
        width: SW,
      },
      null,
      1,
    ) + "\n"
  );
};
for (let row = 0; row < 4; row++) {
  for (let col = 0; col < 4; col++) writeFileSync(join(dir, `s_${col}_${row}.tmj`), streamMap(col, row));
}
const streamPattern = { regexp: "s_(\\d+)_(\\d+)\\.tmj", multiplierX: 160, multiplierY: 120, mapWidth: 160, mapHeight: 120 };
const streamWorld = (flag) => JSON.stringify({ onlyShowAdjacentMaps: flag, patterns: [streamPattern], type: "world" }, null, 4) + "\n";
writeFileSync(join(dir, "stream.world"), streamWorld(true));
writeFileSync(join(dir, "big.world"), streamWorld(false));
