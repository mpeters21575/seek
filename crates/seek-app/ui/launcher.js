(() => {
  const { invoke, listen, mock } = window.Seek;
  const $ = (id) => document.getElementById(id);
  const input = $('q');
  const countEl = $('count');
  const results = $('results');
  const emptyEl = $('empty');
  const scopesEl = $('scopes');

  const SCOPES = [['all', 'All'], ['file', 'Files'], ['folder', 'Folders'], ['app', 'Apps'], ['recent', 'Recent']];
  const KIND = { file: 'Document', folder: 'Folder', app: 'Application' };

  let settings = null;
  let status = null;
  let scope = 'all';
  let rawHits = []; // in rank order, as the engine returned them
  let hits = []; // in display order (grouped); `sel` indexes this
  let heads = []; // group headers: { at, label, n }
  let navMode = false; // moved through results with the keyboard: Space opens Quick Look
  let qlOpen = false;
  let qlSeq = 0;
  let qlPath = null; // file currently shown in Quick Look
  let total = 0;
  let sel = 0;
  let seq = 0;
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

  // ── search ────────────────────────────────────────────────────
  async function run() {
    const my = ++seq;
    let r;
    try {
      r = await invoke('search', { q: input.value, scope });
    } catch (e) {
      console.error('search failed', e);
      return;
    }
    if (!r || my !== seq) return; // superseded by a newer keystroke
    rawHits = r.hits;
    total = r.total;
    arrange(qlOpen && hits[sel] ? hits[sel].path : null);
    render();
  }

  function fmt(n) {
    return n.toLocaleString('en-US');
  }

  function setCount() {
    countEl.textContent = fmt(total) + (total === 1 ? ' match' : ' matches');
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
    });
    for (const r of results.querySelectorAll('.row, .group-head')) r.remove();
    results.appendChild(frag);
    if (resetScroll) results.scrollTop = 0;
    if (hits.length) scrollToSel();
    showSelection();
    if (qlOpen) {
      if (!hits.length) closeQuickLook();
      else if (hits[sel].path !== qlPath) loadQuickLook();
    }
  }

  const icons = {
    folder: $('icon-folder').content,
    file: $('icon-file').content,
    app: $('icon-app').content,
  };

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
    b.className = 'row' + (i === sel ? ' on' : '');
    b.tabIndex = -1;
    b.dataset.i = i;
    b.setAttribute('role', 'option');
    b.setAttribute('aria-selected', String(i === sel));
    const ic = span('icon ' + h.kind);
    ic.appendChild(icons[h.kind].cloneNode(true));
    const txt = span('txt');
    const nm = span('name');
    appendHighlighted(nm, h.name, h.hl);
    const dir = span('dir', h.dir);
    if (h.content) dir.appendChild(span('in-text', ' · text match'));
    txt.append(nm, dir);
    b.append(ic, txt, span('ext', h.ext));
    return b;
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
    if (qlOpen) loadQuickLook();
  }

  function scrollToSel() {
    const row = results.querySelectorAll('.row')[sel];
    if (!row) return;
    // Keep the group header in view when selecting the first item of a group.
    const prev = row.previousElementSibling;
    (prev && prev.classList.contains('group-head') ? prev : row).scrollIntoView({ block: 'nearest' });
    row.scrollIntoView({ block: 'nearest' });
  }

  function setBadge(h, preview, badgeText) {
    const badge = $('badge');
    badge.replaceChildren();
    badge.className = 'badge';
    const p = preview || { type: 'none' };
    if (p.type === 'image') {
      badge.classList.add('rich', 'image');
      const img = document.createElement('img');
      img.alt = '';
      img.src = p.src;
      badge.appendChild(img);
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
        li.appendChild((c.folder ? icons.folder : icons.file).cloneNode(true));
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
    $('sel-dir').textContent = h.dir || h.path;
    $('sel-kind').textContent = KIND[h.kind];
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
    setBadge(h, d.preview, d.badge);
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
    const icon = $('ql-icon');
    icon.className = 'icon ' + h.kind;
    icon.replaceChildren(icons[h.kind].cloneNode(true));
    $('ql-name').textContent = h.name;
    $('ql-dir').textContent = h.dir || h.path;
    $('ql-meta').textContent = d ? [d.size, d.modified].filter((x) => x && x !== '—').join(' · ') : '';
  }

  async function loadQuickLook() {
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
          li.append((c.folder ? icons.folder : icons.file).cloneNode(true), span('nm', c.name), span('sz', c.size));
          ul.appendChild(li);
        }
        if (!q.children.length) {
          qlBody.appendChild(emptyQl('/', 'This folder is empty'));
        } else {
          qlBody.appendChild(ul);
        }
        setQlNote(q.total > q.children.length ? `Showing ${fmt(q.children.length)} of ${fmt(q.total)} items` : `${fmt(q.total)} ${q.total === 1 ? 'item' : 'items'}`);
        break;
      }
      default:
        qlBody.appendChild(emptyQl(q.badge || h.ext || '·', h.kind === 'app' ? 'Press ↵ to start this app' : 'No preview for this kind of file'));
    }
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

  async function openSel(reveal) {
    const h = hits[sel];
    if (!h) return;
    try {
      await invoke('open_item', { path: h.path, name: h.name, kind: h.kind, reveal });
    } catch (e) {
      flash(String(e).slice(0, 40));
    }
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

  // ── input ─────────────────────────────────────────────────────
  input.addEventListener('input', () => {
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
      case 'ArrowDown': e.preventDefault(); select(sel + 1); return true;
      case 'ArrowUp': e.preventDefault(); select(sel - 1); return true;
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
    if (qlOpen && quickLookKeys(e)) return;
    if (e.key === ' ' && navMode && hits.length && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      openQuickLook();
      return;
    }
    switch (e.key) {
      case 'ArrowDown': e.preventDefault(); navMode = true; select(sel + 1); return;
      case 'ArrowUp': e.preventDefault(); navMode = true; select(sel - 1); return;
      case 'PageDown': e.preventDefault(); navMode = true; select(sel + 8); return;
      case 'PageUp': e.preventDefault(); navMode = true; select(sel - 8); return;
      case 'Enter': e.preventDefault(); openSel(e.ctrlKey || e.metaKey); return;
      case 'Tab': e.preventDefault(); cycleScope(e.shiftKey ? -1 : 1); return;
      case 'Escape':
        e.preventDefault();
        if (input.value) {
          input.value = '';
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
  results.addEventListener('dblclick', (e) => {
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
    if (e.target !== input && !e.target.closest('.sel-dir')) e.preventDefault();
  });

  // ── backend events ────────────────────────────────────────────
  listen('seek://shown', () => {
    input.focus();
    input.select();
    run();
  });
  listen('seek://hidden', () => {
    closeQuickLook();
    navMode = false;
    if (settings && settings.clear_on_close) {
      input.value = '';
      sel = 0;
      scope = 'all';
      renderScopes();
    }
    detailCache.clear();
  });
  listen('seek://settings', (e) => {
    settings = e.payload;
    SeekTheme.apply(settings);
    renderGroupSwitch();
    detailCache.clear();
    run();
  });
  listen('seek://status', (e) => {
    const was = status;
    status = e.payload;
    // First index just finished: show results instead of the "building" message.
    if (was && was.scanning && !status.scanning) run();
    else if (!hits.length) render();
  });

  // ── start ─────────────────────────────────────────────────────
  renderScopes();
  invoke('get_state').then((s) => {
    settings = s.settings;
    status = s.status;
    SeekTheme.apply(settings);
    renderGroupSwitch();
    if (mock && !input.value) input.value = 'inv'; // the design's example state
    run();
    input.focus();
  });
})();
