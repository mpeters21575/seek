(() => {
  const { invoke, listen, mock } = window.Seek;
  const $ = (id) => document.getElementById(id);
  const input = $('q');
  const countEl = $('count');
  const results = $('results');
  const emptyEl = $('empty');
  const scopesEl = $('scopes');
  const wordsEl = $('qwords');

  const SCOPES = [['all', 'All'], ['file', 'Files'], ['folder', 'Folders'], ['app', 'Apps'], ['recent', 'Recent']];
  const KIND = { file: 'Document', folder: 'Folder', app: 'Application' };

  let settings = null;
  let status = null;
  let scope = 'all';
  let rawHits = []; // in rank order, as the engine returned them
  let hits = []; // in display order (grouped); `sel` indexes this
  let heads = []; // group headers: { at, label, n }
  let navMode = false; // moved through results with the keyboard: Del moves to the bin
  let qlOpen = false;
  let qlSeq = 0;
  let qlTimer = 0;
  let qlPath = null; // file currently shown in Quick Look
  let total = 0;
  let dupSets = 0; // results that stand for several copies of one file
  let platform = 'windows';
  let keepAfterRun = null; // path to keep selected after the next search (rename)
  let sel = 0;
  let seq = 0;
  let shown = 0; // the search whose results are on screen
  let pendingEnter = null; // Enter pressed before those results arrived
  let detailTimer = 0;
  let flashTimer = 0;
  const detailCache = new Map(); // path → details (small LRU)

  // ── scope pills ───────────────────────────────────────────────
  const pills = SCOPES.map(([id, label]) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'pill';
    b.textContent = label;
    b.tabIndex = -1;
    b.setAttribute('role', 'tab');
    b.addEventListener('mousedown', (e) => e.preventDefault()); // keep focus in the input
    b.addEventListener('click', () => setScope(id));
    scopesEl.appendChild(b);
    return [id, b];
  });
  function renderScopes() {
    for (const [id, b] of pills) {
      b.classList.toggle('on', id === scope);
      b.setAttribute('aria-selected', String(id === scope));
    }
  }
  function setScope(id) {
    scope = id;
    sel = 0;
    renderScopes();
    run();
  }
  function cycleScope(dir) {
    const ids = SCOPES.map((s) => s[0]);
    setScope(ids[(ids.indexOf(scope) + dir + ids.length) % ids.length]);
  }

  // ── grouping ──────────────────────────────────────────────────
  const GROUPS = [['none', 'None'], ['folder', 'Folder'], ['type', 'Type'], ['size', 'Size']];
  const groupBtns = GROUPS.map(([id, label]) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.textContent = label;
    b.tabIndex = -1;
    b.setAttribute('role', 'radio');
    b.addEventListener('mousedown', (e) => e.preventDefault());
    b.addEventListener('click', () => setGroup(id));
    $('group').appendChild(b);
    return [id, b];
  });
  const groupBy = () => (settings && settings.group) || 'none';
  function renderGroupSwitch() {
    for (const [id, b] of groupBtns) {
      b.classList.toggle('on', id === groupBy());
      b.setAttribute('aria-checked', String(id === groupBy()));
    }
  }
  function setGroup(id) {
    if (!settings || id === groupBy()) return;
    const keep = hits[sel] && hits[sel].path;
    settings = { ...settings, group: id };
    renderGroupSwitch();
    arrange(keep);
    render(false);
    invoke('set_settings', { settings }).catch((e) => console.error('could not save grouping', e));
  }
  function cycleGroup() {
    const ids = GROUPS.map((g) => g[0]);
    setGroup(ids[(ids.indexOf(groupBy()) + 1) % ids.length]);
  }

  const TYPES = [
    ['Documents', 'pdf doc docx odt rtf txt md markdown pages tex epub'],
    ['Spreadsheets', 'xls xlsx xlsm ods csv tsv numbers'],
    ['Presentations', 'ppt pptx odp key'],
    ['Images', 'png jpg jpeg jfif gif webp bmp svg ico heic avif tif tiff psd raw'],
    ['Video', 'mp4 m4v mov avi mkv webm wmv ogv'],
    ['Audio', 'mp3 wav m4a aac flac ogg oga opus wma'],
    ['Code', 'rs cs fs vb js mjs cjs ts tsx jsx py java kt go c h cc cpp hpp rb php swift sql sh ps1 bat cmd json yaml yml toml xml html htm css scss less vue svelte dart lua razor xaml csproj sln'],
    ['Archives', 'zip rar 7z tar gz tgz bz2 xz iso'],
    ['Programs', 'exe msi lnk url appref-ms app dmg'],
  ];
  const TYPE_OF = new Map(TYPES.flatMap(([label, exts]) => exts.split(' ').map((e) => [e, label])));
  const MB = 1024 * 1024;
  const SIZES = [[1024 * MB, 'Over 1 GB'], [100 * MB, '100 MB – 1 GB'], [MB, '1 – 100 MB'], [100 * 1024, '100 KB – 1 MB'], [0, 'Under 100 KB']];
  const SIZE_ORDER = [...SIZES.map((s) => s[1]), 'Folders', 'Apps'];

  function groupOf(h) {
    if (h.kind === 'app') return 'Apps';
    switch (groupBy()) {
      case 'folder': return h.dir || '/';
      case 'type': return h.kind === 'folder' ? 'Folders' : TYPE_OF.get((h.ext || '').toLowerCase()) || 'Other files';
      case 'size': return h.kind === 'folder' ? 'Folders' : SIZES.find(([min]) => (h.size || 0) >= min)[1];
      default: return '';
    }
  }

  // Order rawHits into groups (best group first, or largest first for size) and
  // keep `keepPath` selected if it is still there.
  function arrange(keepPath) {
    heads = [];
    if (groupBy() === 'none') {
      hits = rawHits.slice();
    } else {
      const groups = new Map();
      for (const h of rawHits) {
        const k = groupOf(h);
        if (!groups.has(k)) groups.set(k, []);
        groups.get(k).push(h);
      }
      let keys = [...groups.keys()];
      if (groupBy() === 'size') keys.sort((a, b) => SIZE_ORDER.indexOf(a) - SIZE_ORDER.indexOf(b));
      hits = [];
      for (const k of keys) {
        heads.push({ at: hits.length, label: k, n: groups.get(k).length });
        hits.push(...groups.get(k));
      }
    }
    const i = keepPath ? hits.findIndex((h) => h.path === keepPath) : -1;
    sel = i >= 0 ? i : Math.min(sel, Math.max(hits.length - 1, 0));
  }

  // ── query words ───────────────────────────────────────────────
  // A finished word (space after it) becomes a pill in front of the box. The query sent to the
  // engine is still plain text, so pills are only a view of it: `-word` is Exclude, and so on.
  let words = [];
  const query = () => [...words, input.value.trim()].join(' ').trim();
  function wordKind(w) {
    if (settings && settings.regex && w.length > 2 && w.startsWith('/') && w.endsWith('/')) return 'Regex';
    if (w.length > 1 && w.startsWith('-')) return 'Exclude';
    if (/[*?]/.test(w)) return 'Wildcard';
    if (/^\.[a-z0-9]{1,10}$/i.test(w)) return 'Type';
    if (/[\\/]/.test(w)) return 'Folder';
    return 'Contains';
  }
  function pill(w, i) {
    const kind = wordKind(w);
    const text = kind === 'Exclude' ? w.slice(1) : w;
    const p = document.createElement('span');
    p.className = 'qw';
    const label = document.createElement('span');
    label.className = 'qw-kind';
    if (kind === 'Contains' || kind === 'Exclude' || kind === 'Wildcard') {
      const pick = document.createElement('select');
      pick.setAttribute('aria-label', 'Find or leave out "' + text + '"');
      // The engine reads `-a+b*` as one pattern, so a word with `+` can't be turned into Exclude.
      const kinds = !/[*?]/.test(text) ? ['Contains', 'Exclude'] : text.includes('+') && kind !== 'Exclude' ? ['Wildcard'] : ['Wildcard', 'Exclude'];
      for (const k of kinds) pick.add(new Option(k, k, false, k === kind));
      pick.addEventListener('change', () => {
        words[i] = pick.value === 'Exclude' ? '-' + text : text;
        setWords();
      });
      label.append(pick);
    } else {
      label.textContent = kind;
    }
    const t = document.createElement('span');
    t.className = 'qw-text';
    t.textContent = text;
    const x = document.createElement('button');
    x.type = 'button';
    x.className = 'qw-x';
    x.tabIndex = -1;
    x.textContent = '×';
    x.setAttribute('aria-label', 'Remove "' + text + '"');
    x.addEventListener('click', () => {
      words.splice(i, 1);
      setWords();
    });
    p.append(label, t, x);
    return p;
  }
  function renderWords() {
    wordsEl.replaceChildren(...words.map(pill));
    input.placeholder = words.length ? 'Add a word…' : 'Search files, folders, apps…';
    $('qbox').scrollLeft = $('qbox').scrollWidth;
  }
  function setWords() {
    renderWords();
    input.focus();
    sel = 0;
    run();
  }
  // Whitespace ends a word (typed or pasted); the unfinished last one stays in the box.
  function takeWords() {
    const parts = input.value.split(/\s+/);
    if (parts.length < 2) return;
    input.value = parts.pop();
    words.push(...parts.filter(Boolean));
    renderWords();
  }
  function clearQuery() {
    words = [];
    input.value = '';
    renderWords();
  }

  // ── search ────────────────────────────────────────────────────
  async function run() {
    const my = ++seq;
    // Empty search box: no results, just the search bar (like Spotlight).
    const q = query();
    const idle = !q;
    $('panel').classList.toggle('idle', idle);
    if (idle) {
      closeMenu();
      closeQuickLook();
      rawHits = hits = heads = [];
      total = 0;
      dupSets = 0;
      sel = 0;
      render();
      shown = my;
      pendingEnter = null;
      return;
    }
    let r;
    try {
      r = await invoke('search', { q, scope });
    } catch (e) {
      console.error('search failed', e);
      if (my === seq) (shown = my), (pendingEnter = null);
      return;
    }
    if (!r || my !== seq) return; // superseded by a newer keystroke
    rawHits = r.hits;
    total = r.total;
    dupSets = r.dup_sets || 0;
    // Keep the item the user moved to, not its position, when the list changes under them.
    arrange(keepAfterRun ?? ((navMode || qlOpen) && hits[sel] ? hits[sel].path : null));
    keepAfterRun = null;
    render();
    shown = my;
    const enter = pendingEnter;
    pendingEnter = null;
    if (enter) enter();
  }

  function fmt(n) {
    return n.toLocaleString('en-US');
  }

  function setCount() {
    countEl.textContent = fmt(total) + (total === 1 ? ' match' : ' matches') + (dupSets ? ` · ${fmt(dupSets)} duplicate ${dupSets === 1 ? 'set' : 'sets'}` : '');
  }

  // Indexer status chip, right of the brand header.
  function renderIndexer() {
    const el = $('ix');
    if (!status) { el.hidden = true; return; }
    let cls = '', text, tip = '';
    if (status.scanning) {
      cls = 'busy';
      text = status.scanned ? 'Indexing… ' + fmt(status.scanned) + ' items' : 'Indexing…';
    } else if (status.content_building) {
      cls = 'busy';
      text = 'Reading file contents…';
    } else if (status.watching) {
      text = 'Index up to date';
    } else {
      cls = 'off';
      text = 'Not watching for changes';
    }
    if (!status.scanning) {
      tip = fmt(status.indexed) + ' items';
      if (settings && settings.index && settings.index.contents) tip += ' · ' + fmt(status.content_docs) + ' documents';
      if (status.last_scan_ms) tip += ' · last scan ' + (status.last_scan_ms / 1000).toFixed(1) + ' s';
    }
    el.className = 'ix' + (cls ? ' ' + cls : '');
    $('ix-text').textContent = text;
    el.title = tip;
    el.hidden = false;
  }

  function render(resetScroll = true) {
    setCount();
    const indexing = status && status.scanning && status.indexed === 0;
    emptyEl.textContent = indexing ? 'Building your index for the first time…' : 'No matches. Try fewer letters, or widen the scope.';
    emptyEl.hidden = hits.length > 0;
    const frag = document.createDocumentFragment();
    let next = 0;
    hits.forEach((h, i) => {
      if (heads[next] && heads[next].at === i) {
        const head = document.createElement('div');
        head.className = 'group-head';
        head.append(span('label', heads[next].label), span('n', String(heads[next].n)));
        head.title = heads[next].label;
        frag.appendChild(head);
        next++;
      }
      frag.appendChild(rowEl(h, i));
      if (h.copies) frag.appendChild(copiesEl(h, i));
    });
    for (const r of results.querySelectorAll('.row, .group-head, .copies')) r.remove();
    results.appendChild(frag);
    if (resetScroll) results.scrollTop = 0;
    if (hits.length) scrollToSel();
    showSelection();
    if (qlOpen) {
      if (!hits.length) closeQuickLook();
      else if (hits[sel].path !== qlPath) loadQuickLook();
    }
  }

  // File-type icons (fileicons.js): one cloned <svg><use> per row.
  const iconFor = (kind, name) => window.SeekIcons.svgFor(kind, name);
  function iconBox(el, h) {
    if (h.git) {
      el.className = 'icon git';
      el.replaceChildren(window.SeekIcons.icon('git-branch'));
      return el;
    }
    el.className = 'icon ' + h.kind + ' f-' + window.SeekIcons.lookup(h.kind, h.name).family;
    el.replaceChildren(iconFor(h.kind, h.name));
    return el;
  }

  // A repository's `.git` result: its folder, with the `.git` part set apart.
  function fillDir(el, h) {
    el.textContent = h.dir || h.path;
    if (h.git) el.appendChild(span('git-tail', (h.dir.includes('\\') ? '\\' : '/') + '.git'));
    return el;
  }
  const parentOf = (path) => path.replace(/[\\/][^\\/]*$/, '');

  function span(cls, text) {
    const s = document.createElement('span');
    s.className = cls;
    if (text != null) s.textContent = text;
    return s;
  }

  function appendHighlighted(el, name, ranges) {
    if (!ranges || !ranges.length) {
      el.textContent = name;
      return;
    }
    const chars = Array.from(name);
    let at = 0;
    for (const [a, b] of ranges) {
      if (a > at) el.append(chars.slice(at, a).join(''));
      const m = document.createElement('mark');
      m.textContent = chars.slice(a, b).join('');
      el.appendChild(m);
      at = b;
    }
    if (at < chars.length) el.append(chars.slice(at).join(''));
  }

  function rowEl(h, i) {
    const b = document.createElement('button');
    b.type = 'button';
    // A `.git` result is hidden by nature; it gets the repository look instead.
    b.className = 'row' + (i === sel ? ' on' : '') + (h.hidden && !h.git ? ' is-hidden' : '');
    b.tabIndex = -1;
    b.dataset.i = i;
    b.setAttribute('role', 'option');
    b.setAttribute('aria-selected', String(i === sel));
    const ic = iconBox(span('icon'), h);
    const txt = span('txt');
    const nm = span('name');
    appendHighlighted(nm, h.name, h.hl);
    const dir = fillDir(span('dir'), h);
    if (h.content) dir.appendChild(span('in-text', ' · text match'));
    txt.append(nm, dir);
    b.append(ic, txt);
    if (h.copies) {
      const dup = span('dup');
      dup.append(copyIcon(), `${h.copies.length} copies`);
      dup.title = `${h.copies.length} files with this name and size`;
      b.appendChild(dup);
    }
    if (h.git === 'submodule') {
      const sub = span('hid', 'submodule');
      sub.title = 'A repository inside another repository';
      b.appendChild(sub);
    }
    if (h.hidden && !h.git) {
      const hid = span('hid');
      hid.append(window.SeekIcons.icon('eye-slash'), 'Hidden');
      hid.title = 'A hidden file or folder';
      b.appendChild(hid);
    }
    b.append(span('ext', h.ext));
    return b;
  }

  function copyIcon() {
    const NS = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('aria-hidden', 'true');
    const r = document.createElementNS(NS, 'rect');
    for (const [k, v] of Object.entries({ x: 8, y: 8, width: 12, height: 13, rx: 2 })) r.setAttribute(k, v);
    const path = document.createElementNS(NS, 'path');
    path.setAttribute('d', 'M16 8V5a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h2');
    svg.append(r, path);
    return svg;
  }

  // Where the copies are: always listed under their row. Double-click opens one.
  function copiesEl(h, i) {
    const box = document.createElement('div');
    box.className = 'copies';
    box.dataset.i = i;
    for (const c of h.copies) {
      const line = document.createElement('div');
      line.className = 'copy';
      line.dataset.path = c.path;
      line.title = c.path + '\nDouble-click to open, Ctrl+double-click to show in folder';
      line.append(span('d', c.dir), span('m', c.modified));
      box.appendChild(line);
    }
    return box;
  }

  // ── selection & preview pane ──────────────────────────────────
  function select(i) {
    if (!hits.length) return;
    i = Math.max(0, Math.min(i, hits.length - 1));
    if (i === sel) return;
    const rows = results.querySelectorAll('.row');
    rows[sel]?.classList.remove('on');
    rows[sel]?.setAttribute('aria-selected', 'false');
    sel = i;
    rows[sel]?.classList.add('on');
    rows[sel]?.setAttribute('aria-selected', 'true');
    scrollToSel();
    showSelection();
    if (qlOpen) scheduleQuickLook();
  }

  function scrollToSel() {
    const row = results.querySelectorAll('.row')[sel];
    if (!row) return;
    // Keep the group header in view when selecting the first item of a group.
    const prev = row.previousElementSibling;
    (prev && prev.classList.contains('group-head') ? prev : row).scrollIntoView({ block: 'nearest' });
    const next = row.nextElementSibling;
    if (next && next.classList.contains('copies')) next.scrollIntoView({ block: 'nearest' });
    row.scrollIntoView({ block: 'nearest' });
  }

  // `paper`: the preview is a page of a document, drawn as a sheet of paper.
  function setBadge(h, preview, badgeText, paper) {
    const badge = $('badge');
    badge.replaceChildren();
    badge.className = 'badge';
    const p = preview || { type: 'none' };
    if (p.type === 'image') {
      badge.classList.add('rich', paper ? 'paper' : 'image');
      const img = document.createElement('img');
      img.alt = '';
      img.src = p.src;
      badge.appendChild(img);
    } else if (p.type === 'text' && paper) {
      badge.classList.add('rich', 'paper');
      const page = document.createElement('div');
      page.className = 'page';
      page.textContent = p.text;
      badge.appendChild(page);
    } else if (p.type === 'text') {
      badge.classList.add('rich');
      const pre = document.createElement('pre');
      pre.textContent = p.text;
      badge.appendChild(pre);
    } else if (p.type === 'folder') {
      badge.classList.add('rich');
      const ul = document.createElement('ul');
      for (const c of p.children) {
        const li = document.createElement('li');
        if (c.folder) li.className = 'folder';
        li.appendChild(iconFor(c.folder ? 'folder' : 'file', c.name));
        li.append(c.name);
        ul.appendChild(li);
      }
      badge.appendChild(ul);
    } else {
      badge.textContent = badgeText ?? (h.kind === 'folder' ? '/' : h.ext || '·');
    }
  }

  function showSelection() {
    const h = hits[sel];
    const box = $('sel');
    clearTimeout(detailTimer);
    if (!h) {
      box.hidden = true;
      return;
    }
    box.hidden = false;
    $('sel-name').textContent = h.name;
    fillDir($('sel-dir'), h);
    $('sel-kind').textContent = h.git ? 'Git repository' : KIND[h.kind];
    $('sel-git').hidden = true;
    $('sel-path').textContent = h.path;
    $('sel-path').title = h.path;
    const dups = $('sel-copies');
    dups.hidden = !h.copies;
    if (h.copies) {
      $('sel-copies-n').textContent = `${h.copies.length} copies found`;
      $('sel-copies-list').replaceChildren(...h.copies.map((c) => {
        const d = span('', c.dir);
        d.title = c.path;
        return d;
      }));
    }
    const cached = detailCache.get(h.path);
    if (cached) {
      applyDetails(h, cached);
      return;
    }
    setBadge(h, null);
    const pending = h.kind === 'app' ? '—' : '…';
    $('sel-size').textContent = pending;
    $('sel-mod').textContent = pending;
    if (settings && !settings.preview) return;
    // Wait for arrow-key repeats to settle before touching the disk.
    detailTimer = setTimeout(() => loadDetails(h), 45);
  }

  async function loadDetails(h) {
    let d;
    try {
      d = await invoke('details', { path: h.path, kind: h.kind });
    } catch (e) {
      return;
    }
    if (!d.stale) detailCache.set(h.path, d); // a skipped preview must load again next time
    if (detailCache.size > 64) detailCache.delete(detailCache.keys().next().value);
    if (hits[sel] && hits[sel].path === h.path) applyDetails(h, d);
  }

  function applyDetails(h, d) {
    $('sel-kind').textContent = d.kind_label;
    $('sel-size').textContent = d.size;
    $('sel-mod').textContent = d.modified;
    setBadge(h, d.preview, d.badge, d.paper);
    gitDetails(d.git);
  }

  // Branch, remote and the latest activity of a repository (its `.git` result or its folder).
  function gitDetails(g) {
    const box = $('sel-git');
    box.hidden = !g;
    if (!g) return;
    const rows = [['Branch', g.branch ? g.branch + (g.detached ? ' (detached)' : '') : '—'], ['Remote', g.remote || '—'], ['Last commit', g.last_commit || '—']];
    $('sel-git-meta').replaceChildren(...rows.flatMap(([k, v]) => {
      const dt = document.createElement('dt');
      dt.textContent = k;
      const dd = document.createElement('dd');
      dd.textContent = v;
      return [dt, dd];
    }));
    const list = $('sel-git-log');
    list.replaceChildren(...(g.note ? [span('note', g.note)] : g.recent.map((e) => {
      const line = span('entry');
      line.append(span('hash', e.hash), span('msg', e.message), span('when', e.when));
      line.title = e.message;
      return line;
    })));
    list.hidden = !list.childElementCount;
  }

  // ── Quick Look (Space) ────────────────────────────────────────
  const ql = $('ql');
  const qlBody = $('ql-body');
  const qlNote = $('ql-note');

  function openQuickLook() {
    if (!hits[sel]) return;
    qlOpen = true;
    ql.hidden = false;
    loadQuickLook();
  }

  function closeQuickLook() {
    if (!qlOpen) return;
    clearTimeout(qlTimer);
    qlOpen = false;
    qlPath = null;
    qlSeq++;
    ql.hidden = true;
    qlBody.replaceChildren(); // stops video/audio
    input.focus();
  }

  function setQlNote(text) {
    qlNote.textContent = text || '';
    qlNote.hidden = !text;
  }

  function qlHeader(h, d) {
    iconBox($('ql-icon'), h);
    $('ql-name').textContent = h.name;
    fillDir($('ql-dir'), h);
    $('ql-meta').textContent = d ? [d.size, d.modified].filter((x) => x && x !== '—').join(' · ') : '';
  }

  // Arrow-key repeats with Quick Look open: show the name at once, load the file
  // only once the selection rests (each load may read megabytes).
  function scheduleQuickLook() {
    clearTimeout(qlTimer);
    const h = hits[sel];
    if (!h) return;
    qlSeq++; // anything still loading is stale now
    qlPath = h.path;
    qlHeader(h, detailCache.get(h.path));
    qlBody.replaceChildren();
    setQlNote('');
    qlTimer = setTimeout(loadQuickLook, 60);
  }

  async function loadQuickLook() {
    clearTimeout(qlTimer);
    const h = hits[sel];
    if (!h) return;
    const my = ++qlSeq;
    qlPath = h.path;
    qlHeader(h, detailCache.get(h.path));
    qlBody.replaceChildren();
    setQlNote('');
    const [q, d] = await Promise.all([
      invoke('quick_look', { path: h.path, kind: h.kind }).catch(() => ({ type: 'none', badge: '—' })),
      detailCache.get(h.path) || invoke('details', { path: h.path, kind: h.kind }).catch(() => null),
    ]);
    if (d && !d.stale && !detailCache.has(h.path)) {
      detailCache.set(h.path, d);
      if (detailCache.size > 64) detailCache.delete(detailCache.keys().next().value);
    }
    if (my !== qlSeq || !qlOpen) return;
    if (d) qlHeader(h, d);
    renderQuickLook(h, q);
  }

  function renderQuickLook(h, q) {
    const url = (path) => window.Seek.fileSrc(path);
    switch (q.type) {
      case 'text': {
        const el = document.createElement(q.mono ? 'pre' : 'div');
        el.className = q.mono ? 'ql-code' : 'ql-prose';
        el.textContent = q.text;
        qlBody.appendChild(el);
        if (q.truncated) setQlNote('Showing the first 1 MB. Press ↵ to open the whole file.');
        break;
      }
      case 'media': {
        const box = document.createElement('div');
        box.className = 'ql-media';
        if (q.media === 'image') {
          box.classList.add('checker');
          const img = document.createElement('img');
          img.alt = h.name;
          img.src = url(h.path);
          box.appendChild(img);
        } else if (q.media === 'pdf') {
          const f = document.createElement('iframe');
          f.title = h.name;
          f.src = url(h.path) + '#toolbar=0&navpanes=0';
          box.appendChild(f);
        } else if (q.media === 'video') {
          const v = document.createElement('video');
          v.controls = true;
          v.autoplay = true;
          v.src = url(h.path);
          v.onerror = () => setQlNote('This video format can\'t be played here. Press ↵ to open it.');
          box.appendChild(v);
        } else {
          box.classList.add('audio');
          const big = document.createElement('div');
          big.className = 'ql-big';
          big.textContent = h.ext || '♪';
          const a = document.createElement('audio');
          a.controls = true;
          a.autoplay = true;
          a.src = url(h.path);
          a.onerror = () => setQlNote('This audio format can\'t be played here. Press ↵ to open it.');
          box.append(big, a);
        }
        qlBody.appendChild(box);
        break;
      }
      case 'folder': {
        const ul = document.createElement('ul');
        ul.className = 'ql-folder';
        for (const c of q.children) {
          const li = document.createElement('li');
          if (c.folder) li.className = 'folder';
          li.append(iconFor(c.folder ? 'folder' : 'file', c.name), span('nm', c.name), span('sz', c.size));
          ul.appendChild(li);
        }
        if (!q.children.length) {
          qlBody.appendChild(emptyQl('/', h.kind === 'folder' ? 'This folder is empty' : 'This archive is empty'));
        } else {
          qlBody.appendChild(ul);
        }
        setQlNote(q.total > q.children.length ? `Showing ${fmt(q.children.length)} of ${fmt(q.total)} items` : `${fmt(q.total)} ${q.total === 1 ? 'item' : 'items'}`);
        break;
      }
      case 'git':
        qlBody.appendChild(gitView(q));
        setQlNote(q.note || (q.total > q.commits.length ? `Showing ${fmt(q.commits.length)} of ${fmt(q.total)} commits` : `${fmt(q.commits.length)} ${q.commits.length === 1 ? 'commit' : 'commits'}`));
        break;
      case 'doc':
        qlBody.appendChild(docView(q.blocks, q.format || (h.ext || '').toLowerCase()));
        if (q.truncated) setQlNote('Showing the first part of this file. Press ↵ to open the whole file.');
        break;
      default:
        qlBody.appendChild(emptyQl(q.badge || h.ext || '·', h.kind === 'app' ? 'Press ↵ to start this app' : 'No preview for this kind of file'));
    }
  }

  // A repository: summary strip, then the newest commits. With `graph` each commit has a
  // lane and the lines to draw; without (no git program) the entries are a plain timeline.
  const LANE_W = 14;
  const ROW_H = 30;
  function gitView(q) {
    const box = document.createElement('div');
    box.className = 'ql-git';
    const strip = document.createElement('dl');
    strip.className = 'ql-git-strip';
    const cells = [['Branch', q.branch ? q.branch + (q.detached ? ' (detached)' : '') : '—'], ['Remote', q.remote || '—'], ['Commits', q.total != null ? fmt(q.total) : '—'], ['Last commit', q.last_commit || '—']];
    for (const [k, v] of cells) {
      const cell = document.createElement('div');
      const dt = document.createElement('dt');
      dt.textContent = k;
      const dd = document.createElement('dd');
      dd.textContent = v;
      dd.title = v;
      cell.append(dt, dd);
      strip.appendChild(cell);
    }
    box.appendChild(strip);
    if (!q.commits.length) {
      box.appendChild(span('ql-git-none', q.note ? '' : 'No commits yet'));
      return box;
    }
    const lanes = q.graph ? 1 + Math.max(...q.commits.map((c) => Math.max(c.lane, ...c.joins, ...c.outs, ...c.pass))) : 1;
    const list = document.createElement('ol');
    list.className = 'ql-git-log';
    q.commits.forEach((c, i) => {
      const li = document.createElement('li');
      if (c.merge) li.className = 'merge';
      const rail = q.graph ? c : { lane: 0, top: i > 0, joins: [], pass: [], outs: i + 1 < q.commits.length ? [0] : [] };
      const refs = span('refs');
      for (const r of c.refs || []) {
        // The checked-out branch is filled; its copy on the remote is tinted; the rest are outlined.
        const tracks = r.kind === 'remote' && q.branch && r.name.endsWith('/' + q.branch);
        refs.appendChild(span('ref ' + (r.kind === 'head' ? 'head' : tracks ? 'tracks' : 'other'), r.name));
      }
      const msg = span('msg', c.message);
      msg.title = c.message;
      li.append(laneSvg(rail, lanes, c.merge), span('hash', c.hash), refs, msg, span('who', c.author), span('when', c.when));
      list.appendChild(li);
    });
    box.appendChild(list);
    return box;
  }

  function laneSvg(c, lanes, hollow) {
    const NS = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(NS, 'svg');
    const w = lanes * LANE_W;
    const mid = ROW_H / 2;
    const x = (l) => l * LANE_W + LANE_W / 2;
    svg.setAttribute('width', w);
    svg.setAttribute('height', ROW_H);
    svg.setAttribute('viewBox', `0 0 ${w} ${ROW_H}`);
    svg.setAttribute('aria-hidden', 'true');
    svg.classList.add('rail');
    const line = (d, lane) => {
      const p = document.createElementNS(NS, 'path');
      p.setAttribute('d', d);
      p.setAttribute('class', 'l' + (lane % 6));
      svg.appendChild(p);
    };
    for (const l of c.pass) line(`M${x(l)} 0V${ROW_H}`, l);
    if (c.top) line(`M${x(c.lane)} 0V${mid}`, c.lane);
    for (const l of c.joins) line(`M${x(l)} 0C${x(l)} ${mid} ${x(c.lane)} 0 ${x(c.lane)} ${mid}`, l);
    for (const l of c.outs) line(l === c.lane ? `M${x(l)} ${mid}V${ROW_H}` : `M${x(c.lane)} ${mid}C${x(c.lane)} ${ROW_H} ${x(l)} ${mid} ${x(l)} ${ROW_H}`, l);
    const dot = document.createElementNS(NS, 'circle');
    dot.setAttribute('cx', x(c.lane));
    dot.setAttribute('cy', mid);
    dot.setAttribute('r', hollow ? 3.5 : 4);
    dot.setAttribute('class', 'dot l' + (c.lane % 6) + (hollow ? ' hollow' : ''));
    svg.appendChild(dot);
    return svg;
  }

  // Macro-enabled, template and slideshow variants are laid out like their base format.
  const OFFICE_FAMILY = { docm: 'docx', dotx: 'docx', dotm: 'docx', xlsm: 'xlsx', xltx: 'xlsx', xltm: 'xlsx', pptm: 'pptx', ppsx: 'pptx', ppsm: 'pptx', potx: 'pptx', potm: 'pptx' };

  // Word / Excel / PowerPoint, from structured blocks. Only text nodes: nothing in a
  // document can add markup to the launcher.
  // `ext` is the layout: docx (pages), xlsx (sheets) or pptx (slides).
  function docView(blocks, ext) {
    ext = OFFICE_FAMILY[ext] || ext;
    const page = document.createElement('div');
    page.className = 'ql-doc ' + (ext === 'xlsx' ? 'sheet' : ext === 'pptx' ? 'deck' : 'page');
    let box = page; // PowerPoint: blocks of a slide go into that slide's card
    const runs = (el, rs) => {
      for (const r of rs) {
        let node = document.createTextNode(r.text);
        for (const [flag, tag] of [['u', 'u'], ['i', 'em'], ['b', 'strong']]) {
          if (!r[flag]) continue;
          const w = document.createElement(tag);
          w.appendChild(node);
          node = w;
        }
        el.appendChild(node);
      }
      return el;
    };
    for (const b of blocks) {
      switch (b.t) {
        case 'section': {
          const head = document.createElement('div');
          head.className = 'ql-sec';
          head.textContent = b.title;
          if (ext === 'pptx') {
            box = document.createElement('section');
            box.className = 'ql-slide';
            page.append(head, box);
          } else {
            page.appendChild(head);
          }
          break;
        }
        case 'h': box.appendChild(runs(document.createElement('h' + Math.min(6, b.level + 1)), b.runs)); break;
        case 'p': {
          const p = runs(document.createElement('p'), b.runs);
          if (b.list) {
            p.className = 'li';
            p.style.setProperty('--lvl', b.list - 1);
          }
          box.appendChild(p);
          break;
        }
        case 'table': {
          const wrap = document.createElement('div');
          wrap.className = 'tbl';
          const t = document.createElement('table');
          if (ext === 'xlsx') {
            // Column letters and row numbers, as in Excel.
            const tr = t.insertRow();
            tr.className = 'axis';
            tr.appendChild(document.createElement('th'));
            for (let c = 0; c < (b.rows[0] || []).length; c++) {
              const th = document.createElement('th');
              th.textContent = colName(c);
              tr.appendChild(th);
            }
          }
          b.rows.forEach((row, i) => {
            const tr = t.insertRow();
            if (ext === 'xlsx') {
              const th = document.createElement('th');
              th.textContent = i + 1;
              tr.appendChild(th);
            }
            for (const cell of row) {
              const td = document.createElement(b.header && i === 0 && ext !== 'xlsx' ? 'th' : 'td');
              td.textContent = cell;
              if (ext === 'xlsx' && cell !== '' && (!isNaN(Number(cell)) || /^-?\d[\d.]*%$/.test(cell))) td.className = 'num';
              tr.appendChild(td);
            }
          });
          wrap.appendChild(t);
          box.appendChild(wrap);
          break;
        }
        case 'img': {
          const img = document.createElement('img');
          img.alt = '';
          img.src = b.src.startsWith('data:image/') ? b.src : '';
          box.appendChild(img);
          break;
        }
      }
    }
    return page;
  }

  function colName(i) {
    let s = '';
    for (i++; i > 0; i = Math.floor((i - 1) / 26)) s = String.fromCharCode(65 + ((i - 1) % 26)) + s;
    return s;
  }

  function emptyQl(badge, text) {
    const box = document.createElement('div');
    box.className = 'ql-empty';
    const big = document.createElement('div');
    big.className = 'ql-big';
    big.textContent = badge;
    box.append(big, span('', text));
    return box;
  }

  $('ql-close').addEventListener('click', closeQuickLook);
  ql.addEventListener('mousedown', (e) => {
    if (e.target === ql) closeQuickLook(); // click outside the card
  });

  // ── actions ───────────────────────────────────────────────────
  function flash(text) {
    countEl.textContent = text;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(setCount, 1400);
  }

  /** Open an item. A program from the internet or a share needs a yes first: the app says so instead of opening it. */
  async function openHit(h, path, reveal) {
    // A repository's `.git` result opens the repository folder, not `.git` itself.
    if (h.git && !reveal) return invoke('open_item', { path: parentOf(path), name: h.name, kind: 'folder', reveal }).catch((e) => flash(String(e).slice(0, 40)));
    try {
      const why = await invoke('open_item', { path, name: h.name, kind: h.kind, reveal });
      if (!why) return;
      openAsk({
        title: 'Run ' + h.name + '? ' + why,
        ok: 'Run',
        danger: true,
        cancelFirst: true,
        act: () => invoke('open_item', { path, name: h.name, kind: h.kind, reveal, confirmed: true }),
      });
    } catch (e) {
      flash(String(e).slice(0, 40));
    }
  }

  function openSel(reveal) {
    const h = hits[sel];
    if (h) return openHit(h, h.path, reveal);
  }

  async function copySel() {
    const h = hits[sel];
    if (!h) return;
    try {
      await invoke('copy_path', { path: h.path });
      flash('Path copied');
    } catch (e) {
      flash('Copy failed');
    }
  }

  // ── more actions: menu, open with, rename, recycle ────────────
  const menu = $('menu');
  let menuOpen = false;
  let menuItems = [];
  let menuSel = 0;
  const trashName = () => (platform === 'windows' ? 'Recycle Bin' : 'Trash');

  function actionsFor(h) {
    const onDisk = h.kind !== 'app';
    return [
      ['Open', '↵', () => openSel(false)],
      h.kind === 'file' && platform === 'windows' && ['Open with…', '⇧ ↵', openWithSel],
      ['Reveal in folder', 'Ctrl ↵', () => openSel(true)],
      ['Copy path', 'Alt C', copySel],
      onDisk && '-',
      onDisk && ['Rename…', 'F2', renameSel],
      onDisk && ['Move to ' + trashName(), 'Del', recycleSel, 'danger'],
    ].filter(Boolean);
  }

  function openMenu(x, y) {
    const h = hits[sel];
    if (!h) return;
    closeQuickLook();
    menu.replaceChildren();
    menuItems = [];
    for (const a of actionsFor(h)) {
      if (a === '-') {
        menu.appendChild(document.createElement('hr'));
        continue;
      }
      const [label, key, act, cls] = a;
      const b = document.createElement('button');
      b.type = 'button';
      b.setAttribute('role', 'menuitem');
      if (cls) b.classList.add(cls);
      b.append(span('l', label), span('k', key));
      const i = menuItems.length;
      b.addEventListener('click', () => runMenu(i));
      b.addEventListener('mousemove', () => markMenu(i));
      menu.appendChild(b);
      menuItems.push({ b, act });
    }
    menu.hidden = false;
    menuOpen = true;
    markMenu(0);
    if (x == null) {
      const row = results.querySelectorAll('.row')[sel];
      const r = row ? row.getBoundingClientRect() : results.getBoundingClientRect();
      x = r.right - menu.offsetWidth - 12;
      y = r.bottom - 4;
    }
    x = Math.max(8, Math.min(x, innerWidth - menu.offsetWidth - 8));
    if (y + menu.offsetHeight > innerHeight - 8) y = Math.max(8, y - menu.offsetHeight - 40);
    menu.style.left = x + 'px';
    menu.style.top = y + 'px';
  }

  function markMenu(i) {
    menuSel = (i + menuItems.length) % menuItems.length;
    menuItems.forEach((m, j) => m.b.classList.toggle('on', j === menuSel));
  }

  function closeMenu() {
    if (!menuOpen) return;
    menuOpen = false;
    menu.hidden = true;
  }

  function runMenu(i) {
    const m = menuItems[i];
    closeMenu();
    if (m) m.act();
  }

  function menuKeys(e) {
    switch (e.key) {
      case 'ArrowDown': e.preventDefault(); markMenu(menuSel + 1); return true;
      case 'ArrowUp': e.preventDefault(); markMenu(menuSel - 1); return true;
      case 'Enter': case ' ': e.preventDefault(); runMenu(menuSel); return true;
      case 'Escape': case 'Tab': case 'ContextMenu': e.preventDefault(); closeMenu(); return true;
      case 'F10': if (e.shiftKey) { e.preventDefault(); closeMenu(); return true; }
    }
    closeMenu(); // anything else: back to the search box
    return false;
  }

  async function openWithSel() {
    const h = hits[sel];
    if (!h || h.kind !== 'file' || platform !== 'windows') return;
    try {
      await invoke('open_with', { path: h.path });
      invoke('hide'); // the "Open with" chooser must not sit behind the launcher
    } catch (e) {
      flash(String(e).slice(0, 40));
    }
  }

  // Small dialog for rename (with a text field) and for confirming a move to the bin.
  const ask = $('ask');
  const askInput = $('ask-input');
  const askOk = $('ask-ok');
  let askRun = null;

  function openAsk({ title, value = null, ok, danger = false, folder = false, cancelFirst = false, act }) {
    closeQuickLook();
    $('ask-title').textContent = title;
    $('ask-error').textContent = '';
    askInput.hidden = value == null;
    askInput.value = value ?? '';
    askOk.textContent = ok;
    askOk.className = 'ask-btn ' + (danger ? 'danger' : 'primary');
    askRun = act;
    ask.hidden = false;
    if (value != null) {
      askInput.focus();
      const dot = folder ? -1 : value.lastIndexOf('.');
      askInput.setSelectionRange(0, dot > 0 ? dot : value.length); // the name without its extension
    } else {
      // Enter got the user here; a second Enter must not be the yes.
      (cancelFirst ? $('ask-cancel') : askOk).focus();
    }
  }

  function closeAsk() {
    ask.hidden = true;
    askRun = null;
    input.focus();
  }

  $('ask-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    if (!askRun || askOk.disabled) return;
    askOk.disabled = true;
    try {
      await askRun(askInput.value);
      closeAsk();
    } catch (err) {
      $('ask-error').textContent = String(err);
    } finally {
      askOk.disabled = false;
    }
  });
  $('ask-cancel').addEventListener('click', closeAsk);
  ask.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeAsk();
    }
  });
  ask.addEventListener('mousedown', (e) => {
    if (e.target === ask) closeAsk();
  });

  function renameSel() {
    const h = hits[sel];
    if (!h || h.kind === 'app') return;
    openAsk({
      title: 'Rename',
      value: h.name,
      ok: 'Rename',
      folder: h.kind === 'folder',
      act: async (name) => {
        if (name.trim() === h.name) return;
        keepAfterRun = await invoke('rename_item', { path: h.path, name });
        detailCache.clear();
        await run();
        flash('Renamed');
      },
    });
  }

  function recycleSel() {
    const h = hits[sel];
    if (!h || h.kind === 'app') return;
    openAsk({
      title: `Move “${h.name}” to the ${trashName()}?`,
      ok: 'Move to ' + trashName(),
      danger: true,
      act: async () => {
        await invoke('recycle_item', { path: h.path });
        detailCache.clear();
        await run(); // the selection stays at the same position
        flash('Moved to ' + trashName());
      },
    });
  }

  results.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    const row = e.target.closest('.row');
    if (!row) return;
    navMode = true;
    select(Number(row.dataset.i));
    openMenu(e.clientX, e.clientY);
  });
  document.addEventListener('mousedown', (e) => {
    if (menuOpen && !e.target.closest('.menu')) closeMenu();
  });

  // ── input ─────────────────────────────────────────────────────
  input.addEventListener('input', () => {
    takeWords();
    navMode = false;
    sel = 0;
    run();
  });

  function quickLookKeys(e) {
    const plain = !e.ctrlKey && !e.altKey && !e.metaKey;
    switch (e.key) {
      case ' ':
        if (e.shiftKey) break;
        e.preventDefault(); closeQuickLook(); return true;
      case 'Escape': e.preventDefault(); closeQuickLook(); return true;
      case 'ArrowDown': e.preventDefault(); navMode = true; select(sel + 1); return true;
      case 'ArrowUp': e.preventDefault(); navMode = true; select(sel - 1); return true;
      case 'PageDown': e.preventDefault(); qlBody.scrollBy({ top: qlBody.clientHeight * 0.85 }); return true;
      case 'PageUp': e.preventDefault(); qlBody.scrollBy({ top: -qlBody.clientHeight * 0.85 }); return true;
      case 'Home': e.preventDefault(); qlBody.scrollTop = 0; return true;
      case 'End': e.preventDefault(); qlBody.scrollTop = qlBody.scrollHeight; return true;
      case 'Tab': e.preventDefault(); return true;
    }
    // Typing goes back to the search box.
    if (plain && e.key.length === 1) {
      closeQuickLook();
      navMode = false;
    }
    return false;
  }

  input.addEventListener('keydown', (e) => {
    if (!ask.hidden) return;
    if (menuOpen && menuKeys(e)) return;
    if (qlOpen && quickLookKeys(e)) return;
    if ((e.key === 'F10' && e.shiftKey) || e.key === 'ContextMenu') {
      e.preventDefault();
      openMenu();
      return;
    }
    if (e.key === 'F2' && hits.length) {
      e.preventDefault();
      renameSel();
      return;
    }
    // Delete removes letters while typing; after moving through results it means "to the bin".
    if (e.key === 'Delete' && navMode && hits.length && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      recycleSel();
      return;
    }
    // Space: Quick Look, but only after moving into the results (arrow keys or a click).
    // While typing in the search box a space is just a space.
    if (e.key === ' ' && navMode && hits.length && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      openQuickLook();
      return;
    }
    // Backspace in an empty box takes the last pill back into the box, to edit or delete.
    if (e.key === 'Backspace' && !input.value && words.length && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      input.value = words.pop();
      renderWords();
      run();
      return;
    }
    switch (e.key) {
      case 'ArrowDown': e.preventDefault(); navMode = true; select(sel + 1); return;
      case 'ArrowUp': e.preventDefault(); navMode = true; select(sel - 1); return;
      case 'PageDown': e.preventDefault(); navMode = true; select(sel + 8); return;
      case 'PageUp': e.preventDefault(); navMode = true; select(sel - 8); return;
      case 'Enter': {
        e.preventDefault();
        const act = e.shiftKey ? () => openWithSel() : ((reveal) => () => openSel(reveal))(e.ctrlKey || e.metaKey);
        // Results for what was just typed aren't on screen yet: open from those, not the old list.
        if (shown !== seq) pendingEnter = act;
        else act();
        return;
      }
      case 'Tab': e.preventDefault(); cycleScope(e.shiftKey ? -1 : 1); return;
      case 'Escape':
        e.preventDefault();
        if (query()) {
          clearQuery();
          sel = 0;
          run();
        } else {
          invoke('hide');
        }
        return;
    }
    if (e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) navMode = false;
    if (e.altKey && e.code === 'KeyC') {
      e.preventDefault();
      copySel();
    } else if ((e.ctrlKey || e.metaKey) && e.code === 'KeyG') {
      e.preventDefault();
      cycleGroup();
    } else if ((e.ctrlKey || e.metaKey) && e.key === ',') {
      e.preventDefault();
      invoke('open_settings');
    }
  });

  results.addEventListener('mousedown', (e) => e.preventDefault());
  results.addEventListener('click', (e) => {
    const row = e.target.closest('.row');
    if (row) {
      navMode = true;
      select(Number(row.dataset.i));
    }
  });
  results.addEventListener('dblclick', async (e) => {
    const copy = e.target.closest('.copy');
    if (copy) {
      // The copy's own result (a click on a copy line doesn't select its row).
      const h = hits[Number(copy.parentElement.dataset.i)];
      if (h) await openHit(h, copy.dataset.path, e.ctrlKey || e.metaKey);
      return;
    }
    const row = e.target.closest('.row');
    if (row) {
      select(Number(row.dataset.i));
      openSel(e.ctrlKey || e.metaKey);
    }
  });
  $('backdrop').addEventListener('mousedown', () => invoke('hide'));
  $('settings-link').addEventListener('click', (e) => {
    e.preventDefault();
    invoke('open_settings');
  });
  document.addEventListener('mousedown', (e) => {
    if (e.target !== input && !e.target.closest('.sel-dir, .ask, .qw-kind')) e.preventDefault();
  });

  // ── backend events ────────────────────────────────────────────
  listen('seek://shown', () => {
    input.focus();
    input.select();
    run();
  });
  listen('seek://hidden', () => {
    closeQuickLook();
    closeMenu();
    if (!ask.hidden) closeAsk();
    navMode = false;
    if (settings && settings.clear_on_close) {
      clearQuery();
      sel = 0;
      scope = 'all';
      renderScopes();
      run(); // drop the old rows too, so they can't flash on the next show
    }
    detailCache.clear();
  });
  // Brand header: company name and logo from Settings → Branding.
  let brandIcon = null;
  async function renderBrand() {
    const name = (settings && settings.brand_name) || 'Seek';
    $('brand-name').textContent = name;
    $('brand-initial').textContent = Array.from(name.trim())[0]?.toUpperCase() || 'S';
    const icon = (settings && settings.icon) || '';
    if (icon === brandIcon) return;
    brandIcon = icon;
    const data = icon ? await invoke('icon_data').catch(() => null) : null;
    if (brandIcon !== icon) return;
    $('brand-img').hidden = !data;
    $('brand-initial').hidden = !!data;
    $('brand-logo').classList.toggle('has-img', !!data);
    if (data) $('brand-img').src = data;
  }

  listen('seek://settings', (e) => {
    settings = e.payload;
    SeekTheme.apply(settings);
    renderBrand();
    renderGroupSwitch();
    renderIndexer();
    renderWords(); // the regex setting changes what a /word/ is
    detailCache.clear();
    run();
  });
  // "Follow system": the OS theme comes from the app, not from prefers-color-scheme.
  listen('seek://system-theme', (e) => {
    SeekTheme.system = e.payload;
    SeekTheme.apply(settings);
  });
  if (!mock) {
    invoke('system_theme').then((t) => {
      SeekTheme.system = t;
      SeekTheme.apply(settings);
    });
  }
  listen('seek://status', (e) => {
    const was = status;
    status = e.payload;
    renderIndexer();
    // First index just finished: show results instead of the "building" message.
    if (was && was.scanning && !status.scanning) run();
    else if (!hits.length) render();
  });

  // ── updates: notice in the header, click to install ───────────
  const updBtn = $('update');
  const updLabel = $('update-label');
  let update = null; // { version, url, canInstall }
  let updBusy = false;
  function showUpdate(text, cls = '', title = '') {
    updBtn.hidden = !text;
    updBtn.className = 'update' + (cls ? ' ' + cls : '');
    updBtn.disabled = cls === 'busy' || cls === 'done';
    updLabel.textContent = text || '';
    updBtn.title = title;
  }
  function offerUpdate() {
    if (updBusy) return;
    if (!update) return showUpdate('');
    showUpdate('Update to Seek ' + update.version, '', update.canInstall ? 'Download and restart Seek with the new version' : 'Open the release page');
  }
  function updateFailed(e) {
    updBusy = false;
    showUpdate('Update failed – click to retry', 'failed', String(e));
  }
  updBtn.addEventListener('click', async () => {
    if (!update || updBusy) return;
    if (update.canInstall) {
      updBusy = true;
      showUpdate('Downloading…', 'busy');
    }
    try {
      await invoke('install_update');
    } catch (e) {
      updateFailed(e);
    }
  });
  listen('seek://update', (e) => {
    update = e.payload;
    offerUpdate();
  });
  listen('seek://update-progress', (e) => {
    updBusy = true;
    showUpdate(e.payload >= 100 ? 'Restarting…' : `Downloading ${e.payload}%`, 'busy');
  });
  listen('seek://update-error', (e) => updateFailed(e.payload));

  // ── resize ────────────────────────────────────────────────────
  // The grips change the panel's width and the results' height; the transparent window
  // around it follows (same margins as the default 1020 × 800 window around 862 × 404).
  const panel = $('panel');
  const SIZE_KEY = 'seek.launcherSize';
  const DEF = { w: 862, h: 404 };
  const MIN = { w: 640, h: 224 };
  const MARGIN = { w: 1020 - DEF.w, h: 800 - DEF.h };
  let size = { ...DEF };

  function clampSize(s) {
    // Room for the panel's top offset (9% of the screen) and some air below it.
    const maxW = Math.max(MIN.w, screen.availWidth - MARGIN.w);
    const maxH = Math.max(MIN.h, screen.availHeight * 0.91 - MARGIN.h);
    return {
      w: Math.round(Math.min(maxW, Math.max(MIN.w, s.w))),
      h: Math.round(Math.min(maxH, Math.max(MIN.h, s.h))),
    };
  }
  function applySize(s, sendToWindow) {
    size = clampSize(s);
    panel.style.setProperty('--panel-w', size.w + 'px');
    panel.querySelector('.body').style.setProperty('--body-h', size.h + 'px');
    if (sendToWindow && !mock) {
      invoke('resize_launcher', { width: size.w + MARGIN.w, height: size.h + MARGIN.h }).catch(() => {});
    }
  }
  try {
    const saved = JSON.parse(localStorage.getItem(SIZE_KEY) || 'null');
    if (saved && Number.isFinite(saved.w) && Number.isFinite(saved.h)) applySize(saved, true);
  } catch {
    /* no or unreadable saved size: keep the default */
  }

  let drag = null;
  let dragFrame = 0;
  for (const g of panel.querySelectorAll('.grip')) {
    g.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      g.setPointerCapture(e.pointerId);
      drag = { dir: g.dataset.dir, x: e.screenX, y: e.screenY, start: { ...size } };
      document.documentElement.classList.add('resizing');
    });
    g.addEventListener('pointermove', (e) => {
      if (!drag) return;
      const dx = e.screenX - drag.x;
      const dy = e.screenY - drag.y;
      const d = drag.dir;
      // The panel stays centred, so a side moves half as far as the width changes.
      let w = drag.start.w;
      if (d.includes('r')) w += 2 * dx;
      if (d.includes('l')) w -= 2 * dx;
      const h = d.includes('b') ? drag.start.h + dy : drag.start.h;
      const next = { w, h };
      if (!dragFrame) {
        dragFrame = requestAnimationFrame(() => {
          dragFrame = 0;
          if (drag) applySize(drag.next, true);
        });
      }
      drag.next = next;
    });
    const end = () => {
      if (!drag) return;
      if (drag.next) applySize(drag.next, true);
      drag = null;
      document.documentElement.classList.remove('resizing');
      localStorage.setItem(SIZE_KEY, JSON.stringify(size));
    };
    g.addEventListener('pointerup', end);
    g.addEventListener('pointercancel', end);
    g.addEventListener('dblclick', () => {
      applySize(DEF, true);
      localStorage.removeItem(SIZE_KEY);
    });
  }

  // ── start ─────────────────────────────────────────────────────
  renderScopes();
  invoke('get_state').then((s) => {
    settings = s.settings;
    status = s.status;
    renderIndexer();
    platform = s.platform || platform;
    SeekTheme.apply(settings);
    renderBrand();
    renderGroupSwitch();
    // The design's example state; `?q=inv -backup ` opens the mock with pills.
    if (mock && !query()) {
      input.value = new URLSearchParams(location.search).get('q') ?? 'inv';
      takeWords();
    }
    run();
    input.focus();
    invoke('just_updated').then((yes) => {
      if (!yes || update) return;
      showUpdate('Updated to Seek ' + s.version, 'done');
      setTimeout(offerUpdate, 8000);
    });
  });
  invoke('update_info').then((a) => {
    update = a || null;
    offerUpdate();
  });
})();
