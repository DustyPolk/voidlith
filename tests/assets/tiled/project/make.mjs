// Writes the fixture for tests/tiled_project.rs: a map that uses every
// class of the engine's Tiled project, assets/tiled/voidlith.tiled-project.
//
//   floor.png       one grey 8×8 tile, for the light to fall on.
//   source.tmx      written here, as Tiled saves a map: an object of each class, each
//                   setting only some of its members, as Tiled saves only what a person
//                   changed; a colour, a file, an object, an enum and a class property.
//
// Then Tiled itself, with the project loaded, saves it again (make.js) as classes.tmx and
// classes.tmj, and exports classes_resolved.tmj with every member of every class written
// out (--resolve-types-and-properties): Tiled's own answer for the members a map leaves out.
//
// Run from anywhere: node tests/assets/tiled/project/make.mjs (needs tiled on PATH).
import { writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = dirname(fileURLToPath(import.meta.url));
const root = join(dir, "../../../..");
const project = join(root, "assets/tiled/voidlith.tiled-project");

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
writeFileSync(join(dir, "floor.png"), png(8, 8, Buffer.alloc(8 * 8 * 4).fill(Buffer.from([128, 128, 128, 255]))));

// --- The map -------------------------------------------------------------------------------

const [W, H] = [16, 12];
const floor = Array.from({ length: H }, () => Array(W).fill(1).join(",")).join(",\n");
const prop = (name, type, value, propertytype) =>
  `    <property name="${name}"${type === "string" ? "" : ` type="${type}"`}${propertytype ? ` propertytype="${propertytype}"` : ""} value="${value}"/>`;
const object = (id, name, cls, x, y, w, h, props, shape = "") =>
  ` <object id="${id}" name="${name}" type="${cls}" x="${x}" y="${y}"${w ? ` width="${w}" height="${h}"` : ""}>\n` +
  (props.length ? `   <properties>\n${props.map((p) => " " + p).join("\n")}\n   </properties>\n` : "") +
  (shape ? `   ${shape}\n` : "") +
  ` </object>`;
const objects = [
  object(1, "hero", "player", 8, 8, 8, 8, [prop("tags", "string", "player,hero")]),
  object(2, "slime", "spawn", 24, 8, 8, 8, [
    prop("behaviour", "string", "slime"),
    prop("sheet", "string", "slime"),
    prop("tags", "string", "enemy"),
    prop("follows", "object", 1),
  ]),
  object(3, "lamp", "light", 32, 48, 0, 0, [], "<point/>"),
  object(4, "beam", "light", 96, 48, 0, 0, [
    prop("angle", "float", 90),
    prop("color", "color", "#ff40c0ff"),
    prop("direction", "float", 180),
    prop("kind", "string", "spot", "light_kind"),
    prop("radius", "float", 40),
    prop("shadow", "string", "none", "light_shadow"),
  ], "<point/>"),
  object(5, "hum", "sound", 64, 8, 8, 8, [prop("file", "file", "hum.wav"), prop("volume", "float", 0.5)]),
  object(6, "exit", "door", 112, 80, 8, 16, [prop("map", "file", "other.tmx"), prop("to", "string", "entry")]),
  object(7, "slow", "bubble", 48, 64, 32, 32, [prop("rate", "float", 0.25)], "<ellipse/>"),
];
// A class property: the slime's cry, a `sound` with only its file set.
objects[1] = objects[1].replace(
  "   </properties>",
  `    <property name="cry" type="class" propertytype="sound">\n     <properties>\n      <property name="file" type="file" value="cry.wav"/>\n     </properties>\n    </property>\n   </properties>`,
);
const tmx = `<?xml version="1.0" encoding="UTF-8"?>
<map version="1.10" tiledversion="1.12.2" orientation="orthogonal" renderorder="right-down" width="${W}" height="${H}" tilewidth="8" tileheight="8" infinite="0" nextlayerid="3" nextobjectid="8">
 <tileset firstgid="1" name="floor" tilewidth="8" tileheight="8" tilecount="1" columns="1">
  <image source="floor.png" width="8" height="8"/>
 </tileset>
 <layer id="1" name="floor" class="tile_layer" width="${W}" height="${H}">
  <data encoding="csv">
${floor}
</data>
 </layer>
 <objectgroup id="2" name="things" class="object_layer">
  <properties>
   <property name="ysort" type="bool" value="true"/>
  </properties>
${objects.join("\n")}
 </objectgroup>
</map>
`;
writeFileSync(join(dir, "source.tmx"), tmx);

const tiled = (...args) => execFileSync("tiled", args, { env: { ...process.env, QT_QPA_PLATFORM: "offscreen" }, stdio: "inherit" });
tiled("--project", project, "-e", join(dir, "make.js"));
tiled("--project", project, "--resolve-types-and-properties", "--export-map", "json", join(dir, "classes.tmx"), join(dir, "classes_resolved.tmj"));
