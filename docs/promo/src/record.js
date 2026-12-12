const { chromium } = require('playwright');
const fs = require('fs');
const FPS = 30, DUR = +(process.env.DUR || 45.5), OUT = 'frames';
const ONLY = process.env.ONLY ? process.env.ONLY.split(',').map(Number) : null; // preview: only these times
fs.rmSync(OUT, { recursive: true, force: true }); fs.mkdirSync(OUT);
const sfx = [];
(async () => {
  const b = await chromium.launch();
  const ctx = await b.newContext({ viewport: { width: 1080, height: 1920 }, deviceScaleFactor: 1 });
  await ctx.addInitScript({ path: 'stagehook.js' });
  const p = await ctx.newPage();
  await p.goto('http://127.0.0.1:5393/stage.html');
  await p.waitForFunction(() => document.querySelectorAll('iframe').length === 3);
  const fr = {};
  for (const id of ['main', 'side1', 'side2']) {
    const h = await p.$(`#${id} iframe`); fr[id] = await h.contentFrame(); await fr[id].waitForSelector('#q');
  }
  await p.evaluate(() => document.fonts.ready);
  await new Promise((r) => setTimeout(r, 600));
  const setup = (f, theme, accent, name) => f.evaluate(([theme, accent, name]) => {
    const h = document.documentElement; h.classList.remove('preview-page'); document.body.style.background = 'transparent';
    h.dataset.theme = theme; h.style.setProperty('--accent', accent); h.dataset.accent = name;
  }, [theme, accent, name]);
  await setup(fr.main, 'dark', '#f2b35a', 'amber');
  await setup(fr.side1, 'dark', '#8fc3ff', 'sky');
  await setup(fr.side2, 'light', '#f29bb3', 'rose');
  await fr.main.evaluate(() => { const q = document.getElementById('q'); q.value = ''; q.dispatchEvent(new Event('input', { bubbles: true })); });
  await p.$eval('#main iframe', (e) => e.focus()); await fr.main.focus('#q');
  await p.evaluate(() => { TL.caps = [
    [0.25, 2.7, 'Still *searching?*'],
    [7.9, 12.4, 'Type *three* *letters.*'],
    [12.6, 16.2, 'Duplicates? | *Folded.*'],
    [16.6, 21.2, '*Space* = | Quick Look'],
    [21.4, 24.4, 'Even the *old* | Office files.'],
    [25.0, 28.2, 'Hidden files? | *Marked.*'],
    [28.6, 32.1, 'A download? | Seek *asks* *first.*'],
    [32.5, 36.2, 'Always *up* *to* *date.*'],
    [36.8, 40.3, 'Make it *yours.*'],
  ]; });
  const key = async (k, t, sound = 'click') => { await p.keyboard.press(k); if (sound) sfx.push([t, sound]); };
  const typeAt = (s, t0, d) => [...s].map((ch, i) => [t0 + i * d, () => key(ch, t0 + i * d)]);
  const theme = (patch) => () => fr.main.evaluate((o) => { const h = document.documentElement; if (o.theme) h.dataset.theme = o.theme; if (o.accent) { h.style.setProperty('--accent', o.accent); h.dataset.accent = o.name; } }, patch);
  const refocus = async () => { await p.$eval('#main iframe', (e) => e.focus()); await fr.main.focus('#q'); };
  const emit = (ev, payload) => () => fr.main.evaluate(([ev, payload]) => window.__stageEmit(ev, payload), [ev, payload]);
  const actions = [
    [8.3, refocus],
    ...typeAt('inv', 8.4, .22),
    [13.0, async () => { // put the ring around the "3 copies" badge
      const r = await fr.main.evaluate(() => { const e = document.querySelector('.dup'); if (!e) return null; const b = e.getBoundingClientRect(); return [b.left, b.top, b.width, b.height]; });
      if (r) await p.evaluate((r) => Object.assign(document.getElementById('ring').style, { left: r[0] - 8 + 'px', top: r[1] - 8 + 'px', width: r[2] + 16 + 'px', height: r[3] + 16 + 'px' }), r);
    }],
    [16.7, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('template', 16.8, .075),
    [18.0, () => key('Space', 18.0, 'space')],
    [20.6, () => key('Escape', 20.6, null)],
    [20.7, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('budget', 20.8, .07),
    [21.4, () => key('Space', 21.4, 'space')],
    [24.6, () => key('Escape', 24.6, null)],
    [24.9, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('invoic', 25.0, .07),
    [25.9, async () => { // ring around the first Hidden label
      const r = await fr.main.evaluate(() => { const e = document.querySelector('.hid'); if (!e) return null; const b = e.getBoundingClientRect(); return [b.left, b.top, b.width, b.height]; });
      if (r) await p.evaluate((r) => Object.assign(document.getElementById('ring').style, { left: r[0] - 8 + 'px', top: r[1] - 8 + 'px', width: r[2] + 16 + 'px', height: r[3] + 16 + 'px' }), r);
    }],
    [28.5, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('setup', 28.6, .08),
    [29.3, () => key('ArrowDown', 29.3, null)],
    [29.35, () => key('ArrowUp', 29.35, null)],
    [29.7, () => key('Enter', 29.7, 'space')],
    [32.1, () => key('Escape', 32.1, null)],
    [32.3, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); await p.keyboard.type('inv'); }],
    ...[[32.9, true, 412803], [33.2, true, 413120], [33.5, true, 413544], [33.8, true, 413961], [34.1, false, 414017]].map(([t, scanning, indexed]) => [t, emit('seek://status', { indexed, scanning, watching: true, content_docs: 18244, content_building: false, apps: 143, last_scan_ms: 6120, memory_mb: 46.2, roots: ['~'], drives: [] })]),
    [34.4, emit('seek://update', { version: '0.7.0', url: '#', canInstall: true })],
    [35.0, async () => { await fr.main.evaluate(() => document.getElementById('update').click()); sfx.push([35.0, 'click']); }],
    ...[[35.2, 20], [35.5, 40], [35.7, 60], [35.9, 80], [36.1, 100]].map(([t, v]) => [t, emit('seek://update-progress', v)]),
    [37.6, theme({ accent: '#8fc3ff', name: 'sky' })],
    [38.3, theme({ theme: 'light' })],
    [39.0, theme({ accent: '#7fd6a8', name: 'mint' })],
  ].sort((a, c) => a[0] - c[0]);
  const N = Math.round(DUR * FPS);
  let ai = 0;
  for (let i = 0; i < N; i++) {
    const t = i / FPS;
    while (ai < actions.length && actions[ai][0] <= t) { await actions[ai][1](); ai++; await new Promise((r) => setTimeout(r, 60)); }
    if (ONLY && !ONLY.some((x) => Math.abs(x - t) < .5 / FPS)) continue;
    await p.evaluate((t) => render(t), t);
    await p.screenshot({ path: `${OUT}/${String(i).padStart(5, '0')}.jpg`, type: 'jpeg', quality: 90 });
  }
  fs.writeFileSync('sfx.json', JSON.stringify(sfx));
  console.log('frames', N);
  await b.close();
})();
