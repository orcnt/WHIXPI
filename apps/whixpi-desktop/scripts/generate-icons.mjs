#!/usr/bin/env node
/**
 * Generates clean local offline WHIXPI brand icons (PNG + ICO) without external downloads.
 */
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';

const outDir = path.resolve(import.meta.dirname, '..', 'src-tauri', 'icons');
fs.mkdirSync(outDir, { recursive: true });

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) {
      c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crcBuf]);
}

function renderIconPng(size) {
  const raw = Buffer.alloc((size * 4 + 1) * size);
  const radius = size * 0.22;

  for (let y = 0; y < size; y++) {
    const rowOffset = y * (size * 4 + 1);
    raw[rowOffset] = 0;
    for (let x = 0; x < size; x++) {
      const px = rowOffset + 1 + x * 4;
      // Rounded square mask
      const dx = Math.max(radius - x, 0, x - (size - 1 - radius));
      const dy = Math.max(radius - y, 0, y - (size - 1 - radius));
      const dist = Math.hypot(dx, dy);
      if (dist > radius + 0.6) {
        raw[px] = 0;
        raw[px + 1] = 0;
        raw[px + 2] = 0;
        raw[px + 3] = 0;
        continue;
      }

      const alpha = dist > radius - 0.6 ? Math.round(((radius + 0.6 - dist) / 1.2) * 255) : 255;

      // Warm charcoal background (#1c1915) with crisp amber acoustic waveform bars (#e58e35)
      let r = 0x1c;
      let g = 0x19;
      let b = 0x15;

      const nx = x / size;
      const ny = y / size;

      // Subtle inner border ring
      if (nx < 0.06 || nx > 0.94 || ny < 0.06 || ny > 0.94) {
        r = 0x3b;
        g = 0x31;
        b = 0x26;
      }

      // 5 acoustic waveform bars (minimal, geometric WHIXPI mark)
      const bars = [
        { cx: 0.24, halfH: 0.14 },
        { cx: 0.37, halfH: 0.28 },
        { cx: 0.50, halfH: 0.34 },
        { cx: 0.63, halfH: 0.22 },
        { cx: 0.76, halfH: 0.13 }
      ];
      const barHalfW = 0.042;
      for (const bar of bars) {
        if (Math.abs(nx - bar.cx) <= barHalfW && Math.abs(ny - 0.5) <= bar.halfH) {
          r = 0xe5;
          g = 0x8e;
          b = 0x35;
          break;
        }
      }

      raw[px] = r;
      raw[px + 1] = g;
      raw[px + 2] = b;
      raw[px + 3] = alpha;
    }
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const idat = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', idat),
    pngChunk('IEND', Buffer.alloc(0))
  ]);
}

function buildIcoFromPngs(entries) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2); // ICO
  header.writeUInt16LE(entries.length, 4);

  const dirBuffers = [];
  let offset = 6 + entries.length * 16;
  for (const { size, png } of entries) {
    const dir = Buffer.alloc(16);
    dir[0] = size >= 256 ? 0 : size;
    dir[1] = size >= 256 ? 0 : size;
    dir[2] = 0;
    dir[3] = 0;
    dir.writeUInt16LE(1, 4);
    dir.writeUInt16LE(32, 6);
    dir.writeUInt32LE(png.length, 8);
    dir.writeUInt32LE(offset, 12);
    dirBuffers.push(dir);
    offset += png.length;
  }

  return Buffer.concat([header, ...dirBuffers, ...entries.map((e) => e.png)]);
}

const p32 = renderIconPng(32);
const p128 = renderIconPng(128);
const p256 = renderIconPng(256);

fs.writeFileSync(path.join(outDir, '32x32.png'), p32);
fs.writeFileSync(path.join(outDir, '128x128.png'), p128);
fs.writeFileSync(path.join(outDir, '128x128@2x.png'), p256);
fs.writeFileSync(path.join(outDir, 'icon.ico'), buildIcoFromPngs([
  { size: 32, png: p32 },
  { size: 128, png: p128 },
  { size: 256, png: p256 }
]));

console.log('generate-icons: wrote 32x32.png, 128x128.png, 128x128@2x.png, icon.ico');
