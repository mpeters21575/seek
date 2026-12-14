// Renders Seek's app icon from the SVG sources here into the PNG and ICO files Tauri uses.
// Up to 32 px a simpler drawing (no glass, thicker lines) keeps the S readable.
// Run from this folder: node make_icons.js (needs Playwright with Chromium).
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

const source = (n) => (n <= 32 ? 'icon-small.svg' : 'icon.svg');

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  const png = {};
  for (const n of [16, 24, 32, 48, 64, 128, 256, 512]) {
    const svg = fs.readFileSync(path.join(__dirname, source(n)), 'utf8');
    await page.setViewportSize({ width: n, height: n });
    await page.setContent(`<body style="margin:0;background:transparent">${svg.replace('<svg ', `<svg width="${n}" height="${n}" `)}</body>`);
    png[n] = await page.screenshot({ omitBackground: true });
  }
  await browser.close();
  for (const [name, n] of [['32x32.png', 32], ['128x128.png', 128], ['128x128@2x.png', 256], ['icon.png', 512]]) {
    fs.writeFileSync(path.join(__dirname, name), png[n]);
  }
  // ICO with PNG entries (Windows Vista and later read these).
  const sizes = [16, 24, 32, 48, 64, 128, 256];
  const head = Buffer.alloc(6 + 16 * sizes.length);
  head.writeUInt16LE(0, 0); head.writeUInt16LE(1, 2); head.writeUInt16LE(sizes.length, 4);
  let off = head.length;
  sizes.forEach((n, i) => {
    const e = 6 + 16 * i;
    head.writeUInt8(n % 256, e); head.writeUInt8(n % 256, e + 1);
    head.writeUInt16LE(1, e + 4); head.writeUInt16LE(32, e + 6);
    head.writeUInt32LE(png[n].length, e + 8); head.writeUInt32LE(off, e + 12);
    off += png[n].length;
  });
  fs.writeFileSync(path.join(__dirname, 'icon.ico'), Buffer.concat([head, ...sizes.map((n) => png[n])]));
  console.log('icons written');
})();
