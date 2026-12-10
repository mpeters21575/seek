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
  let hits = [];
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
    hits = r.hits;
    total = r.total;
    sel = Math.min(sel, Math.max(hits.length - 1, 0));
    render();
  }

  function fmt(n) {
    return n.toLocaleString('en-US');
  }

  function setCount() {
    countEl.textContent = fmt(total) + (total === 1 ? ' match' : ' matches');
  }

  function render() {
    setCount();
    const indexing = status && status.scanning && status.indexed === 0;
    emptyEl.textContent = indexing ? 'Building your index for the first time…' : 'No matches. Try fewer letters, or widen the scope.';
    emptyEl.hidden = hits.length > 0;
    const frag = document.createDocumentFragment();
    hits.forEach((h, i) => frag.appendChild(rowEl(h, i)));
    for (const r of results.querySelectorAll('.row')) r.remove();
    results.appendChild(frag);
    results.scrollTop = 0;
    if (hits.length) scrollToSel();
    showSelection();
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
  }

  function scrollToSel() {
    results.querySelectorAll('.row')[sel]?.scrollIntoView({ block: 'nearest' });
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
    detailCache.set(h.path, d);
    if (detailCache.size > 64) detailCache.delete(detailCache.keys().next().value);
    if (hits[sel] && hits[sel].path === h.path) applyDetails(h, d);
  }

  function applyDetails(h, d) {
    $('sel-kind').textContent = d.kind_label;
    $('sel-size').textContent = d.size;
    $('sel-mod').textContent = d.modified;
    setBadge(h, d.preview, d.badge);
  }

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
    sel = 0;
    run();
  });

  input.addEventListener('keydown', (e) => {
    switch (e.key) {
      case 'ArrowDown': e.preventDefault(); select(sel + 1); return;
      case 'ArrowUp': e.preventDefault(); select(sel - 1); return;
      case 'PageDown': e.preventDefault(); select(sel + 8); return;
      case 'PageUp': e.preventDefault(); select(sel - 8); return;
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
    if (e.altKey && e.code === 'KeyC') {
      e.preventDefault();
      copySel();
    } else if ((e.ctrlKey || e.metaKey) && e.key === ',') {
      e.preventDefault();
      invoke('open_settings');
    }
  });

  results.addEventListener('mousedown', (e) => e.preventDefault());
  results.addEventListener('click', (e) => {
    const row = e.target.closest('.row');
    if (row) select(Number(row.dataset.i));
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
    if (mock && !input.value) input.value = 'inv'; // the design's example state
    run();
    input.focus();
  });
})();
