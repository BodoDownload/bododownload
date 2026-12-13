#!/usr/bin/env node
// Regenerate the checked-in NSIS artwork with Node 22.18+, Playwright and Chrome.
// Only the artwork generator needs a browser. Windows builds use the BMPs directly.
import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { GET } from '../../site/src/pages/[scene].svg.ts';

const { chromium } = createRequire(import.meta.url)('playwright');
const root = new URL('../../', import.meta.url);
const data = (file, mime) =>
  `data:${mime};base64,${readFileSync(new URL(file, root)).toString('base64')}`;

// NSIS loads uncompressed Windows bitmaps. Each 24-bit row starts on a 4-byte
// boundary, and the first row in the file is the bottom edge of the image.
function bitmap(width, height, pixels) {
  const stride = Math.ceil(width * 3 / 4) * 4;
  const bmp = Buffer.alloc(54 + stride * height);
  bmp.write('BM');
  bmp.writeUInt32LE(bmp.length, 2);
  bmp.writeUInt32LE(54, 10);
  bmp.writeUInt32LE(40, 14);
  bmp.writeUInt32LE(width, 18);
  bmp.writeUInt32LE(height, 22);
  bmp.writeUInt16LE(1, 26);
  bmp.writeUInt16LE(24, 28);
  bmp.writeUInt32LE(stride * height, 34);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const i = 4 * (y * width + x);
      const j = 54 + (height - y - 1) * stride + 3 * x;
      bmp[j] = pixels[i + 2];
      bmp[j + 1] = pixels[i + 1];
      bmp[j + 2] = pixels[i];
    }
  }
  return bmp;
}

const browser = await chromium.launch({ channel: 'chrome' });
try {
  const page = await browser.newPage();
  const logo = data('design/brand/app-icon.svg', 'image/svg+xml');
  const font = data('site/src/assets/fonts/geist.woff2', 'font/woff2');
  for (const [name, width, height, scene] of [
    ['sidebar', 164, 314, 'valley-portrait'],
    ['header', 150, 57, 'valley'],
  ]) {
    const landscape = await GET({ params: { scene } }).text();
    const pixels = await page.evaluate(async ({ name, width, height, logo, font, landscape }) => {
      const image = async (src) => {
        const img = new Image();
        img.src = src;
        await img.decode();
        return img;
      };
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext('2d', { alpha: false });
      const sidebar = name === 'sidebar';
      ctx.fillStyle = sidebar ? '#f3f1ea' : '#fff';
      ctx.fillRect(0, 0, width, height);
      const sky = sidebar ? 140 : 0;
      const art = landscape.replace('width="100%" height="100%"', `width="${width}" height="${height - sky}"`);
      ctx.drawImage(await image('data:image/svg+xml;base64,' + btoa(art)), 0, sky);
      const size = sidebar ? 74 : 40;
      ctx.drawImage(await image(logo), (width - size) / 2, sidebar ? 24 : 8, size, size);
      if (sidebar) {
        const face = new FontFace('Geist', `url(${font})`, { weight: '100 900' });
        document.fonts.add(await face.load());
        ctx.letterSpacing = '-0.3px';
        const parts = [['Bodo', 700, '#111110'], ['Download', 500, '#6b685f']];
        let x = width / 2;
        for (const [text, weight] of parts) {
          ctx.font = `${weight} 15px Geist`;
          x -= ctx.measureText(text).width / 2;
        }
        for (const [text, weight, color] of parts) {
          ctx.font = `${weight} 15px Geist`;
          ctx.fillStyle = color;
          ctx.fillText(text, x, 124);
          x += ctx.measureText(text).width;
        }
      }
      return Array.from(ctx.getImageData(0, 0, width, height).data);
    }, { name, width, height, logo, font, landscape });
    writeFileSync(new URL(`src-tauri/icons/setup-${name}.bmp`, root), bitmap(width, height, pixels));
  }
} finally {
  await browser.close();
}
