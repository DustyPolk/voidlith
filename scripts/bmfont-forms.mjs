#!/usr/bin/env node
// Writes the XML, binary and packed forms of a BMFont text file and its page.
//
//   node scripts/bmfont-forms.mjs [text.fnt] [out-dir]
//
// Defaults: assets/fonts/small.fnt into tests/assets/fonts. It writes small_xml.fnt,
// small_bin.fnt, small_packed.fnt and small_packed.png.
//
// This script follows AngelCode's BMFont file format page (angelcode.com/products/bmfont/
// doc/file_format.html) and shares no code with the engine's reader, so a misreading in one
// does not hide in the other.

import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { dirname, basename, join, relative } from 'node:path';
import { inflateSync, deflateSync } from 'node:zlib';

const [src = 'assets/fonts/small.fnt', outDir = 'tests/assets/fonts'] = process.argv.slice(2);

function parseText(text) {
  const font = { info: {}, common: {}, pages: [], chars: [], kernings: [] };
  for (const line of text.split(/\r?\n/)) {
    const m = line.trim().match(/^(\w+)\s*(.*)$/);
    if (!m) continue;
    const attrs = {};
    for (const a of m[2].matchAll(/(\w+)=("[^"]*"|\S*)/g)) attrs[a[1]] = a[2].replace(/^"|"$/g, '');
    if (m[1] === 'info') font.info = attrs;
    else if (m[1] === 'common') font.common = { packed: '0', alphaChnl: '0', redChnl: '4', greenChnl: '4', blueChnl: '4', ...attrs };
    else if (m[1] === 'page') font.pages[Number(attrs.id)] = attrs.file;
    else if (m[1] === 'char') font.chars.push(attrs);
    else if (m[1] === 'kerning') font.kernings.push(attrs);
  }
  return font;
}

const esc = (v) => String(v).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const attrs = (o, keys) => keys.filter((k) => o[k] !== undefined).map((k) => `${k}="${esc(o[k])}"`).join(' ');

const CHAR_KEYS = ['id', 'x', 'y', 'width', 'height', 'xoffset', 'yoffset', 'xadvance', 'page', 'chnl'];
const INFO_KEYS = ['face', 'size', 'bold', 'italic', 'charset', 'unicode', 'stretchH', 'smooth', 'aa', 'padding', 'spacing', 'outline'];
const COMMON_KEYS = ['lineHeight', 'base', 'scaleW', 'scaleH', 'pages', 'packed', 'alphaChnl', 'redChnl', 'greenChnl', 'blueChnl'];

function toXml(font, pageFiles) {
  const out = ['<?xml version="1.0"?>', '<font>'];
  out.push(`  <info ${attrs(font.info, INFO_KEYS)}/>`);
  out.push(`  <common ${attrs(font.common, COMMON_KEYS)}/>`);
  out.push('  <pages>');
  pageFiles.forEach((file, id) => out.push(`    <page id="${id}" file="${esc(file)}" />`));
  out.push('  </pages>');
  out.push(`  <chars count="${font.chars.length}">`);
  for (const c of font.chars) out.push(`    <char ${attrs(c, CHAR_KEYS)}/>`);
  out.push('  </chars>');
  out.push(`  <kernings count="${font.kernings.length}">`);
  for (const k of font.kernings) out.push(`    <kerning ${attrs(k, ['first', 'second', 'amount'])}/>`);
  out.push('  </kernings>', '</font>', '');
  return out.join('\n');
}

function block(type, data) {
  const head = Buffer.alloc(5);
  head.writeUInt8(type, 0);
  head.writeUInt32LE(data.length, 1);
  return Buffer.concat([head, data]);
}

function toBinary(font, pageFiles) {
  const [padUp, padRight, padDown, padLeft] = (font.info.padding ?? '0,0,0,0').split(',').map(Number);
  const [spaceH, spaceV] = (font.info.spacing ?? '0,0').split(',').map(Number);
  const info = Buffer.alloc(14);
  info.writeInt16LE(Number(font.info.size ?? 0), 0);
  info.writeUInt8((font.info.smooth === '1' ? 1 : 0) | (font.info.unicode === '1' ? 2 : 0) | (font.info.italic === '1' ? 4 : 0) | (font.info.bold === '1' ? 8 : 0), 2);
  info.writeUInt8(0, 3);
  info.writeUInt16LE(Number(font.info.stretchH ?? 100), 4);
  info.writeUInt8(Number(font.info.aa ?? 1), 6);
  [padUp, padRight, padDown, padLeft, spaceH, spaceV, Number(font.info.outline ?? 0)].forEach((v, i) => info.writeUInt8(v, 7 + i));
  const common = Buffer.alloc(15);
  const c = font.common;
  [c.lineHeight, c.base, c.scaleW, c.scaleH, c.pages].forEach((v, i) => common.writeUInt16LE(Number(v), i * 2));
  common.writeUInt8(c.packed === '1' ? 0x80 : 0, 10);
  [c.alphaChnl, c.redChnl, c.greenChnl, c.blueChnl].forEach((v, i) => common.writeUInt8(Number(v ?? 0), 11 + i));
  const pages = Buffer.concat(pageFiles.map((f) => Buffer.from(f + '\0', 'utf8')));
  const chars = Buffer.alloc(20 * font.chars.length);
  font.chars.forEach((ch, i) => {
    const o = i * 20;
    chars.writeUInt32LE(Number(ch.id), o);
    ['x', 'y', 'width', 'height'].forEach((k, j) => chars.writeUInt16LE(Number(ch[k]), o + 4 + j * 2));
    ['xoffset', 'yoffset', 'xadvance'].forEach((k, j) => chars.writeInt16LE(Number(ch[k]), o + 12 + j * 2));
    chars.writeUInt8(Number(ch.page ?? 0), o + 18);
    chars.writeUInt8(Number(ch.chnl ?? 15), o + 19);
  });
  const kerns = Buffer.alloc(10 * font.kernings.length);
  font.kernings.forEach((k, i) => {
    kerns.writeUInt32LE(Number(k.first), i * 10);
    kerns.writeUInt32LE(Number(k.second), i * 10 + 4);
    kerns.writeInt16LE(Number(k.amount), i * 10 + 8);
  });
  const face = Buffer.from((font.info.face ?? '') + '\0', 'utf8');
  return Buffer.concat([Buffer.from([0x42, 0x4d, 0x46, 3]), block(1, Buffer.concat([info, face])), block(2, common), block(3, pages), block(4, chars), block(5, kerns)]);
}

function readPng(file) {
  const d = readFileSync(file);
  let at = 8, width = 0, height = 0;
  const idat = [];
  while (at < d.length) {
    const len = d.readUInt32BE(at), type = d.toString('latin1', at + 4, at + 8), body = d.subarray(at + 8, at + 8 + len);
    if (type === 'IHDR') {
      width = body.readUInt32BE(0);
      height = body.readUInt32BE(4);
      if (body[8] !== 8 || body[9] !== 6 || body[12] !== 0) throw new Error('only 8-bit RGBA PNGs that are not interlaced are read');
    } else if (type === 'IDAT') idat.push(body);
    at += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(idat)), stride = width * 4, px = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)], line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= 4 ? px[y * stride + i - 4] : 0, b = y ? px[(y - 1) * stride + i] : 0, c = y && i >= 4 ? px[(y - 1) * stride + i - 4] : 0;
      let p = 0;
      if (filter === 1) p = a;
      else if (filter === 2) p = b;
      else if (filter === 3) p = (a + b) >> 1;
      else if (filter === 4) {
        const pa = Math.abs(b - c), pb = Math.abs(a - c), pc = Math.abs(a + b - 2 * c);
        p = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      px[y * stride + i] = (line[i] + p) & 255;
    }
  }
  return { width, height, px };
}

const crcTable = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 255] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function writePng(file, width, height, px) {
  const chunk = (type, body) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(body.length, 0);
    head.write(type, 4, 'latin1');
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), body])), 0);
    return Buffer.concat([head, body, tail]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  const raw = Buffer.alloc((width * 4 + 1) * height);
  for (let y = 0; y < height; y++) px.copy(raw, y * (width * 4 + 1) + 1, y * width * 4, (y + 1) * width * 4);
  writeFileSync(file, Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]));
}

function pack(font, page) {
  const slots = Math.ceil(font.chars.length / 4), cols = 16, cell = { w: 6, h: 7 };
  const width = cols * cell.w, height = Math.ceil(slots / cols) * cell.h;
  const px = Buffer.alloc(width * height * 4);
  const channelOf = [2, 1, 0, 3], chnlOf = [1, 2, 4, 8];
  const chars = font.chars.map((c, i) => {
    const slot = Math.floor(i / 4), sx = (slot % cols) * cell.w, sy = Math.floor(slot / cols) * cell.h;
    const [w, h] = [Number(c.width), Number(c.height)];
    if (w > cell.w || h > cell.h) throw new Error(`glyph ${c.id} does not fit a ${cell.w}x${cell.h} slot`);
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) px[((sy + y) * width + sx + x) * 4 + channelOf[i % 4]] = page.px[((Number(c.y) + y) * page.width + Number(c.x) + x) * 4 + 3];
    }
    return { ...c, x: sx, y: sy, chnl: chnlOf[i % 4] };
  });
  return { chars, width, height, px };
}

const font = parseText(readFileSync(src, 'utf8'));
mkdirSync(outDir, { recursive: true });
const pageFile = font.pages[0];
const pageRel = join(dirname(src), pageFile);
const outRel = relative(outDir, pageRel).split('\\').join('/');

writeFileSync(join(outDir, 'small_xml.fnt'), toXml(font, [outRel]));
writeFileSync(join(outDir, 'small_bin.fnt'), toBinary(font, [outRel]));

const packed = pack(font, readPng(pageRel));
const packedFont = {
  ...font,
  info: { ...font.info, face: 'small packed' },
  common: { ...font.common, scaleW: packed.width, scaleH: packed.height, packed: '1', alphaChnl: 0, redChnl: 0, greenChnl: 0, blueChnl: 0 },
  chars: packed.chars,
};
writePng(join(outDir, 'small_packed.png'), packed.width, packed.height, packed.px);
const text = [
  `info ${attrs(packedFont.info, INFO_KEYS).replace(/="([^"]*)"/g, (_, v) => (/^[\w,.-]*$/.test(v) && v !== '' ? `=${v}` : `="${v}"`))}`,
  `common ${attrs(packedFont.common, COMMON_KEYS).replace(/"/g, '')}`,
  `page id=0 file="small_packed.png"`,
  `chars count=${packedFont.chars.length}`,
  ...packedFont.chars.map((c) => `char ${CHAR_KEYS.map((k) => `${k}=${c[k]}`).join(' ')}`),
  `kernings count=${font.kernings.length}`,
  ...font.kernings.map((k) => `kerning first=${k.first} second=${k.second} amount=${k.amount}`),
  '',
].join('\n');
writeFileSync(join(outDir, 'small_packed.fnt'), text);
console.log(`wrote ${basename(outDir)}: small_xml.fnt small_bin.fnt small_packed.fnt small_packed.png`);
