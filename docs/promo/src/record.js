const { chromium } = require('playwright');
const fs = require('fs');
const T = JSON.parse(fs.readFileSync('timeline.json', 'utf8'));
const FPS = 30, DUR = T.dur, OUT = 'frames';
const ONLY = process.env.ONLY ? process.env.ONLY.split(',').map(Number) : null; // preview: only these times
fs.rmSync(OUT, { recursive: true, force: true }); fs.mkdirSync(OUT);
const sfx = [];
(async () => {
  const b = await chromium.launch();
  const ctx = await b.newContext({ viewport: { width: 1080, height: 1920 }, deviceScaleFactor: 1 });
  await ctx.addInitScript({ path: 'stagehook.js' });
  const p = await ctx.newPage();
  p.on('pageerror', (e) => { console.error('page error:', e.message); process.exitCode = 1; });
  await p.goto('http://127.0.0.1:5393/stage.html');
  await p.waitForFunction(() => window.ready);
  const fr = {};
  for (const id of ['main', 'side1', 'side2']) {
    const h = await p.$(`#${id} iframe`); fr[id] = await h.contentFrame(); await fr[id].waitForSelector('#q', { state: 'attached' });
  }
  fr.set = await (await p.$('#set iframe')).contentFrame(); await fr.set.waitForSelector('.info', { state: 'attached' });
  await p.evaluate(() => document.fonts.ready);
  await new Promise((r) => setTimeout(r, 600));
  const setup = (f, theme, accent, name) => f.evaluate(([theme, accent, name]) => {
    const h = document.documentElement; h.classList.remove('preview-page'); document.body.style.background = 'transparent';
    h.dataset.theme = theme; h.style.setProperty('--accent', accent); h.dataset.accent = name;
  }, [theme, accent, name]);
  await setup(fr.main, 'dark', '#f2b35a', 'amber');
  await setup(fr.side1, 'dark', '#f29bb3', 'rose');
  await setup(fr.side2, 'light', '#f2b35a', 'amber');
  await fr.main.evaluate(() => { const q = document.getElementById('q'); q.value = ''; q.dispatchEvent(new Event('input', { bubbles: true })); });
  await p.$eval('#main iframe', (e) => e.focus()); await fr.main.focus('#q');
  await p.evaluate(() => { const c = (s, a, b, text) => [T[s] + a, T[s] + b, text]; TL.caps = [
    c('hook', .2, 2.6, '*412,803* files. | You need *one.*'),
    c('type', .5, 4.0, 'Type *three* *letters.*'),
    c('dups', .1, 2.0, 'Duplicates? | *Folded.*'),
    c('ql', .1, 3.1, '*Space* = | Quick Look'),
    c('old', .1, 1.9, 'Even from | the *nineties.*'),
    c('scopes', .1, 1.5, '*Tab* through | the scopes.'),
    c('pills', .1, 1.5, 'Words become | *pills.*'),
    c('pills', 1.7, 3.1, '*Exclude* what | you skip.'),
    c('regex', .1, 1.6, 'Write a | *regex.*'),
    c('wild', .1, 2.5, 'Or a simple | *wildcard.*'),
    c('git', .1, 3.9, 'Git repos? | *One* *row* *each.*'),
    c('page', .1, 2.7, 'PDF or Word? | A *real* *page.*'),
    c('hidden', .1, 1.7, 'Hidden files? | *Marked.*'),
    c('run', .1, 4.0, 'A download? | Seek *asks* *first.*'),
    c('settings', .2, 3.6, 'Every setting | *explains* *itself.*'),
    c('index', .2, 3.6, 'Always *up* *to* *date.*'),
    c('themes', .2, 3.2, 'Make it *yours.*'),
  ]; });
  const key = async (k, t, sound = 'click') => { await p.keyboard.press(k); if (sound) sfx.push([t, sound]); };
  const typeAt = (s, t0, d) => [...s].map((ch, i) => [t0 + i * d, () => key(ch, t0 + i * d)]);
  const theme = (patch) => () => fr.main.evaluate((o) => { const h = document.documentElement; if (o.theme) h.dataset.theme = o.theme; if (o.accent) { h.style.setProperty('--accent', o.accent); h.dataset.accent = o.name; } }, patch);
  const refocus = async () => { await p.$eval('#main iframe', (e) => e.focus()); await fr.main.focus('#q'); };
  // Closes a preview or dialog if one is open, then empties the box. Pills stay when the box
  // text is cleared; Esc clears them too.
  const clear = async () => { await refocus();
    for (let i = 0; i < 3; i++) await fr.main.evaluate(() => { const q = document.getElementById('q'); if (q.value || document.querySelector('.qw')) q.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); }); };
  const ringOn = (sel) => async () => { const r = await fr.main.evaluate((sel) => { const e = document.querySelector(sel); if (!e) return null; const b = e.getBoundingClientRect(); return [b.left, b.top, b.width, b.height]; }, sel);
    if (!r) return console.error('ring: nothing matches', sel);
    await p.evaluate((r) => Object.assign(document.getElementById('ring').style, { left: r[0] - 8 + 'px', top: r[1] - 8 + 'px', width: r[2] + 16 + 'px', height: r[3] + 16 + 'px' }), r); };
  // Space opens Quick Look only after moving into the results.
  const look = (t) => [[t - .1, () => key('ArrowDown', t, null)], [t - .05, () => key('ArrowUp', t, null)], [t, () => key('Space', t, 'space')]];
  const emit = (ev, payload) => () => fr.main.evaluate(([ev, payload]) => window.__stageEmit(ev, payload), [ev, payload]);
  const s = T;
  const actions = [
    [s.type + .3, refocus],
    ...typeAt('inv', s.type + .7, .22),
    [s.dups + .3, ringOn('.dup')],
    [s.ql, clear], ...typeAt('template', s.ql + .1, .05), ...look(s.ql + .7),
    [s.old - .1, () => key('Escape', s.old, null)],
    [s.old, clear], ...typeAt('budget', s.old + .05, .04), ...look(s.old + .45),
    [s.scopes - .1, () => key('Escape', s.scopes, null)],
    [s.scopes, clear], ...typeAt('in', s.scopes + .05, .06),
    ...[.4, .65, .9, 1.15, 1.4].map((d) => [s.scopes + d, async () => { await key('Tab', s.scopes + d); await ringOn('.pill.on')(); }]),
    // Pills: two words, flip the second to Exclude, add a type.
    [s.pills, clear], ...typeAt('invoice ', s.pills + .1, .05), ...typeAt('backup ', s.pills + .6, .05),
    [s.pills + 1.1, ringOn('.qw:nth-child(2)')],
    [s.pills + 1.7, async () => { await fr.main.evaluate(() => { const s = document.querySelectorAll('.qw select')[1]; s.value = 'Exclude'; s.dispatchEvent(new Event('change')); }); sfx.push([s.pills + 1.7, 'click']); await refocus(); }],
    ...typeAt('.pdf ', s.pills + 2.4, .07),
    [s.regex, clear], ...typeAt('/^inv.*pdf$/ ', s.regex + .1, .045),
    [s.wild, clear], ...typeAt('inv*.pdf ', s.wild + .1, .06), ...typeAt('-invis* ', s.wild + 1.2, .06),
    // Git repositories, and their history in Quick Look.
    [s.git, clear], ...typeAt('.git', s.git + .1, .08), ...look(s.git + 1.4),
    [s.page - .1, () => key('Escape', s.page, null)],
    [s.page, clear], ...typeAt('guide', s.page + .1, .07), [s.page + .8, ringOn('.badge.paper')],
    [s.hidden, clear], ...typeAt('invoic', s.hidden + .1, .05), [s.hidden + .6, ringOn('.hid:has(svg)')],
    // Opening a download asks first.
    [s.run, clear], ...typeAt('setup', s.run + .1, .06),
    [s.run + .7, () => key('ArrowDown', s.run + .7, null)], [s.run + .75, () => key('ArrowUp', s.run + .75, null)],
    [s.run + .95, () => key('Enter', s.run + .95, 'space')],
    [s.settings - .1, () => key('Escape', s.settings, null)],
    [s.settings + 1.2, () => fr.set.evaluate(() => { const i = [...document.querySelectorAll('.info')].find((e) => /USB/.test(e.dataset.tip || '')); if (i) i.dispatchEvent(new MouseEvent('mouseover', { bubbles: true })); })],
    [s.settings + 3.0, () => fr.set.evaluate(() => document.getElementById('tip').hidden = true)],
    [s.settings + .5, async () => { await clear(); await p.keyboard.type('inv'); }],
    ...[[.9, true, 412803], [1.2, true, 413120], [1.5, true, 413544], [1.8, true, 413961], [2.1, false, 414017]].map(([d, scanning, indexed]) => [s.index + d, emit('seek://status', { indexed, scanning, watching: true, content_docs: 18244, content_building: false, apps: 143, last_scan_ms: 6120, memory_mb: 46.2, roots: ['~'], drives: [] })]),
    [s.index + 2.3, emit('seek://update', { version: '0.9.0', url: '#', canInstall: true })],
    [s.index + 2.8, async () => { await fr.main.evaluate(() => document.getElementById('update').click()); sfx.push([s.index + 2.8, 'click']); }],
    ...[[2.95, 20], [3.1, 40], [3.25, 60], [3.4, 80], [3.55, 100]].map(([d, v]) => [s.index + d, emit('seek://update-progress', v)]),
    [s.themes + 1.0, theme({ accent: '#8fc3ff', name: 'sky' })],
    [s.themes + 1.7, theme({ theme: 'light' })],
    [s.themes + 2.4, theme({ accent: '#7fd6a8', name: 'mint' })],
  ].sort((a, c) => a[0] - c[0]);
  // sounds that follow the picture: a pop for every chip, a whoosh for every camera move to a new scene
  for (const t of await p.evaluate(() => CHIPS.map((c) => c[1]))) sfx.push([t, 'pop']);
  for (const k of ['dups', 'ql', 'old', 'scopes', 'pills', 'regex', 'wild', 'git', 'page', 'hidden', 'run', 'settings', 'index', 'themes']) sfx.push([s[k] - .1, 'whoosh']);
  const N = Math.round(DUR * FPS);
  let ai = 0;
  for (let i = 0; i < N; i++) {
    const t = i / FPS;
    // draw first: an action can only focus or measure a panel that is on screen at its time
    if (ai < actions.length && actions[ai][0] <= t) await p.evaluate((t) => render(t), t);
    while (ai < actions.length && actions[ai][0] <= t) { await actions[ai][1](); ai++; await new Promise((r) => setTimeout(r, 60)); }
    if (ONLY && !ONLY.some((x) => Math.abs(x - t) < .5 / FPS)) continue;
    await p.evaluate((t) => render(t), t);
    await p.screenshot({ path: `${OUT}/${String(i).padStart(5, '0')}.jpg`, type: 'jpeg', quality: 90 });
  }
  fs.writeFileSync('sfx.json', JSON.stringify(sfx));
  console.log('frames', N);
  await b.close();
})();
