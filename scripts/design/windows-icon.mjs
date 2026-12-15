#!/usr/bin/env node
// Regenerate with Node and sharp (also installed by the Astro site).
// Windows uses the whole brand tile. Other platforms keep their own padding.
import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';

const root = new URL('../../', import.meta.url);
const require = createRequire(new URL('site/package.json', root));
const sharp = createRequire(require.resolve('astro'))('sharp');
const svg = readFileSync(new URL('design/brand/app-icon.svg', root));

// Include the taskbar sizes for 100% through 400% scaling, plus the native
// window's 256px source and common Explorer and small icon sizes.
const sizes = [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 128, 256];
const directory = Buffer.alloc(6 + 16 * sizes.length);
directory.writeUInt16LE(1, 2);
directory.writeUInt16LE(sizes.length, 4);
const frames = [];
let offset = directory.length;
for (const [i, size] of sizes.entries()) {
  // Supersample the vector for each frame so the corners stay smooth.
  const png = await sharp(svg, { density: 144 })
    .resize(size, size)
    .png({ compressionLevel: 9 })
    .toBuffer();
  const entry = 6 + 16 * i;
  directory[entry] = directory[entry + 1] = size === 256 ? 0 : size;
  directory.writeUInt16LE(1, entry + 4);
  directory.writeUInt16LE(32, entry + 6);
  directory.writeUInt32LE(png.length, entry + 8);
  directory.writeUInt32LE(offset, entry + 12);
  frames.push(png);
  offset += png.length;
}
writeFileSync(new URL('src-tauri/icons/icon.ico', root), Buffer.concat([directory, ...frames]));
