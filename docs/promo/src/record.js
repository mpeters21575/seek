const { chromium } = require('playwright');
const fs = require('fs');
const FPS = 30, DUR = +(process.env.DUR || 54.65), OUT = 'frames';
const ONLY = process.env.ONLY ? process.env.ONLY.split(',').map(Number) : null; // preview: only these times
fs.rmSync(OUT, { recursive: true, force: true }); fs.mkdirSync(OUT);
const sfx = [];
(async () => {
  const b = await chromium.launch();
  const ctx = await b.newContext({ viewport: { width: 1080, height: 1920 }, deviceScaleFactor: 1 });
  await ctx.addInitScript({ path: 'stagehook.js' });
  const p = await ctx.newPage();
  await p.goto('http://127.0.0.1:5393/stage.html');
  await p.waitForFunction(() => document.querySelectorAll('iframe').length === 4);
  const fr = {};
  for (const id of ['main', 'side1', 'side2']) {
    const h = await p.$(`#${id} iframe`); fr[id] = await h.contentFrame(); await fr[id].waitForSelector('#q');
  }
  fr.set = await (await p.$('#set iframe')).contentFrame(); await fr.set.waitForSelector('.info');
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
    [25.0, 27.3, '*Tab* through | the scopes.'],
    [27.5, 29.4, 'Add *.pdf* | to filter.'],
    [29.7, 32.4, 'Hidden files? | *Marked.*'],
    [32.9, 36.4, 'A download? | Seek *asks* *first.*'],
    [36.9, 41.0, 'Every setting | *explains* *itself.*'],
    [41.7, 45.0, 'Always *up* *to* *date.*'],
    [45.6, 49.0, 'Make it *yours.*'],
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
    ...typeAt('in', 25.0, .07),
    ...[25.5, 25.9, 26.3, 26.7, 27.1].map((t) => [t, async () => { await key('Tab', t); await (async () => { const r = await fr.main.evaluate(() => { const e = document.querySelector('.pill.on'); if (!e) return null; const b = e.getBoundingClientRect(); return [b.left, b.top, b.width, b.height]; });
      if (r) await p.evaluate((r) => Object.assign(document.getElementById('ring').style, { left: r[0] - 8 + 'px', top: r[1] - 8 + 'px', width: r[2] + 16 + 'px', height: r[3] + 16 + 'px' }), r); })(); }]),
    [27.5, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('invoice .pdf', 27.6, .055),
    [29.6, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('invoic', 29.7, .07),
    [30.5, async () => { const r = await fr.main.evaluate(() => { const e = document.querySelector('.hid'); if (!e) return null; const b = e.getBoundingClientRect(); return [b.left, b.top, b.width, b.height]; });
      if (r) await p.evaluate((r) => Object.assign(document.getElementById('ring').style, { left: r[0] - 8 + 'px', top: r[1] - 8 + 'px', width: r[2] + 16 + 'px', height: r[3] + 16 + 'px' }), r); }],
    [32.8, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); }],
    ...typeAt('setup', 32.9, .08),
    [33.6, () => key('ArrowDown', 33.6, null)],
    [33.65, () => key('ArrowUp', 33.65, null)],
    [34.0, () => key('Enter', 34.0, 'space')],
    [36.5, () => key('Escape', 36.5, null)],
    [37.6, async () => { await fr.set.evaluate(() => { const i = [...document.querySelectorAll('.info')].find((e) => /network/i.test(e.dataset.tip || '')); if (i) i.dispatchEvent(new MouseEvent('mouseover', { bubbles: true })); }); }],
    [39.3, () => fr.set.evaluate(() => document.getElementById('tip').hidden = true)],
    [41.45, async () => { await refocus(); await p.keyboard.press('ControlOrMeta+A'); await p.keyboard.press('Backspace'); await p.keyboard.type('inv'); }],
    ...[[42.05, true, 412803], [42.35, true, 413120], [42.65, true, 413544], [42.95, true, 413961], [43.25, false, 414017]].map(([t, scanning, indexed]) => [t, emit('seek://status', { indexed, scanning, watching: true, content_docs: 18244, content_building: false, apps: 143, last_scan_ms: 6120, memory_mb: 46.2, roots: ['~'], drives: [] })]),
    [43.55, emit('seek://update', { version: '0.7.0', url: '#', canInstall: true })],
    [44.15, async () => { await fr.main.evaluate(() => document.getElementById('update').click()); sfx.push([44.15, 'click']); }],
    ...[[44.35, 20], [44.65, 40], [44.85, 60], [45.05, 80], [45.25, 100]].map(([t, v]) => [t, emit('seek://update-progress', v)]),
    [46.75, theme({ accent: '#8fc3ff', name: 'sky' })],
    [47.45, theme({ theme: 'light' })],
    [48.15, theme({ accent: '#7fd6a8', name: 'mint' })],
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
