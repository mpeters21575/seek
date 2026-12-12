(() => {
  const { invoke, listen } = window.Seek;
  const $ = (id) => document.getElementById(id);

  let st = null; // { settings, settingsFile, status, platform, autostart }
  let recording = false;
  let hint = null;
  // Start-up toggle requests: whole-state replies (get_state, set_settings) that were
  // requested before the latest toggle, or while one is in flight, must not overwrite it.
  let autostartSeq = 0;
  let autostartPending = 0;

  /** Take a whole-state reply, keeping our autostart value if the reply may be stale. */
  function adopt(view, seqAtRequest) {
    const keep = autostartPending > 0 || seqAtRequest !== autostartSeq;
    const autostart = st ? st.autostart : view.autostart;
    st = { ...st, ...view };
    if (keep) st.autostart = autostart;
  }

  function showSaved() {
    $('saved').className = 'saved';
    $('saved').textContent = 'Saved instantly to ' + st.settingsFile;
  }

  const PRESETS = [['Ctrl', 'Space'], ['Alt', 'Space'], ['Ctrl', 'Shift', 'F'], ['Ctrl', 'Ctrl']];
  const BEHAVIOR = [
    ['fuzzy', 'Fuzzy matching', 'invc finds Invoice'],
    ['regex', 'Regular expressions', 'Wrap a query in slashes: /inv.*\\.pdf$/'],
    ['recency', 'Rank by recent use', 'Things you open often rise to the top'],
    ['preview', 'Show preview pane', 'Details for the selected result'],
    ['clear_on_close', 'Clear query on close', 'Start empty every time'],
    ['confirm_run', 'Ask before running downloads', 'Programs from the internet or a network share'],
  ];
  const INDEX_OPTS = [
    ['contents', 'Search inside documents', 'Text in PDF, DOCX, MD, code'],
    ['hidden', 'Include hidden files', 'Dotfiles and system folders'],
    ['external', 'External and network drives', 'Indexed when connected'],
  ];
  // Hover text for the info icon after each setting: what it does, in plain words.
  const TIPS = {
    hotkey: 'The keys you press to open Seek from anywhere. Click the box, then press the keys you want to use.',
    presets: 'Ready-made key combinations. Click one to use it. "Double-tap Ctrl" means pressing Ctrl twice quickly.',
    fuzzy: 'Finds what you mean even if you skip letters or make a small typo. For example, "invc" still finds "Invoice".',
    regex: 'For exact patterns. A word between slashes is matched against names as a regular expression, for example /^IMG_\\d+\\.jpg$/. Upper and lower case are the same.',
    recency: 'Files and apps you open often move up the list, so the things you use most are quickest to reach.',
    preview: 'Shows a panel next to the results with details about the selected item, such as its size, date and a small preview.',
    clear_on_close: 'Every time you open Seek, the search box starts empty. Turn it off to see your last search again.',
    confirm_run: 'Before Seek starts a program that was downloaded or sits on a network share, it asks you first. Programs installed on this computer start right away.',
    autostart: 'Seek starts by itself when you turn on your computer, so the hotkey works right away.',
    check_updates: 'Seek checks now and then whether a newer version exists and offers it in the launcher. Nothing changes until you click to install. "Check now" works even when this is off.',
    roots: 'The folders and drives Seek looks through. Only things stored here show up in your searches.',
    skip: 'Folders, names or file types Seek leaves out of its search. Type one and press Enter to add it, for example *.tmp.',
    index_dir: 'Where Seek keeps its own list of your files. Change it to keep that list on another drive. Your own files are not moved.',
    contents: 'Also searches the words inside your documents, not only their names. This takes a little more time and memory.',
    hidden: 'Also finds files and folders that are normally hidden, such as system files and app settings.',
    external: 'Also searches USB sticks, external disks and network drives while they are connected.',
    theme: 'Light or dark colours for the search window. "Follow system" matches the setting of your computer.',
    accent: 'The highlight colour for the selected result and buttons. The last circle lets you pick any colour.',
    density: 'How much space each result gets. Compact fits more on screen, Roomy is easier to read.',
    branding: 'Show your own logo and company name at the top of the search window. The logo is also used as the tray icon.',
    sample: 'A small example of how the search window looks with your choices. It is not a setting itself.',
  };
  const LOCK_SVG = '<svg viewBox="0 0 24 24" width="11" height="11" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-label="Built in"><rect x="5" y="11" width="14" height="9" rx="2"></rect><path d="M8 11V8a4 4 0 0 1 8 0v3"></path></svg>';
  const INFO_SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"></circle><path d="M12 11v5"></path><circle cx="12" cy="7.6" r=".6" fill="currentColor"></circle></svg>';
  function info(id) {
    const i = el('span', 'info');
    i.tabIndex = 0;
    i.dataset.tip = TIPS[id];
    i.setAttribute('role', 'img');
    i.setAttribute('aria-label', TIPS[id]);
    i.innerHTML = INFO_SVG;
    return i;
  }

  const THEMES = [['dark', 'Dark'], ['light', 'Light'], ['system', 'Follow system']];
  const DENSITIES = [['compact', 'Compact', 26], ['comfortable', 'Comfortable', 34], ['roomy', 'Roomy', 44]];

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };
  const fmt = (n) => Number(n || 0).toLocaleString('en-US');

  // Saves run one after another, in order: two quick toggles must not race, or the
  // older reply could land last and undo the newer change.
  let saveQueue = Promise.resolve();
  let saveSeq = 0;
  let saving = 0; // saves sent and not yet answered
  function save(patch, onError) {
    const next = structuredClone(st.settings);
    patch(next);
    st.settings = next; // optimistic, so the UI responds instantly
    render();
    const mine = ++saveSeq;
    saving++;
    saveQueue = saveQueue.then(async () => {
      const seqAtRequest = autostartSeq;
      try {
        const r = await invoke('set_settings', { settings: next });
        // A newer change is queued: keep showing it instead of this older state.
        if (mine === saveSeq) adopt(r, seqAtRequest);
        showSaved();
        hint = null;
      } catch (e) {
        const seqAtRefresh = autostartSeq;
        const r = await invoke('get_state');
        if (mine === saveSeq) adopt(r, seqAtRefresh);
        if (onError) onError(String(e));
        else hint = String(e);
      }
      saving--;
      render();
    });
    return saveQueue;
  }

  function toggle(id, label, sub, on, flip) {
    const b = el('button', 'switch');
    b.type = 'button';
    b.setAttribute('role', 'switch');
    b.dataset.id = id;
    b.setAttribute('aria-checked', String(on));
    const t = el('span', 'switch-text');
    const l = el('span', 'switch-label', label);
    if (TIPS[id]) l.appendChild(info(id));
    // Fixed in policy.toml: show the value, and say why it can't be changed.
    const locked = (st.locked || []).includes(id);
    t.append(l, el('span', 'switch-sub', locked ? 'Set by your administrator' : sub));
    const track = el('span', 'track');
    track.appendChild(el('span', 'knob'));
    b.append(t, track);
    b.disabled = locked;
    if (!locked) b.addEventListener('click', flip);
    return b;
  }

  function pill(label, on, onClick, extra) {
    const b = el('button', 'pill' + (on ? ' on' : '') + (extra ? ' ' + extra : ''), label);
    b.type = 'button';
    b.addEventListener('click', onClick);
    return b;
  }

  function comboLabel(c) {
    return c[0] === c[1] && c.length === 2 ? 'Double-tap ' + c[0] : c.join(' + ');
  }

  /** The external-drives switch names the drives it adds, so nothing is indexed unseen. */
  function optSub(id, sub) {
    if (id !== 'external') return sub;
    if (!st.settings.index.external) return 'Off: only the locations above';
    const d = st.status.drives || [];
    return d.length ? 'Also indexing ' + d.join(', ') : sub;
  }

  function render() {
    const s = st.settings;
    SeekTheme.apply({ ...s, theme: 'dark', density: 'comfortable', preview: true }); // settings page itself stays dark
    document.documentElement.style.setProperty('--accent', s.accent);
    $('saved').textContent = $('saved').textContent || 'Saved instantly to ' + st.settingsFile;

    // Hotkey
    const combo = $('combo');
    combo.replaceChildren(...s.hotkey.map((k) => el('kbd', null, k)));
    const rec = $('recorder');
    rec.classList.toggle('rec', recording);
    const h = $('rec-hint');
    h.className = 'rec-hint' + (hint ? ' error' : '');
    h.textContent = hint || (recording ? 'Press your new combination…' : 'Click, then press any key combination');
    $('presets').replaceChildren(
      ...PRESETS.map((p) =>
        pill(comboLabel(p), p.join('+') === s.hotkey.join('+'), () => {
          recording = false;
          save((n) => (n.hotkey = p));
        }, 'preset'),
      ),
    );

    // Behavior
    const startLabel = st.platform === 'windows' ? 'Start with Windows' : 'Open at login';
    $('behavior').replaceChildren(
      ...BEHAVIOR.map(([id, label, sub]) => toggle(id, label, sub, s[id], () => save((n) => (n[id] = !n[id])))),
      toggle('autostart', startLabel, 'Waits in the tray, ready for the hotkey', !!st.autostart, flipAutostart),
    );

    // Updates & about. Turned off in settings.toml (disable_updates): no switch to suggest otherwise.
    $('update-opts').replaceChildren(
      ...(s.disable_updates ? [] : [toggle('check_updates', 'Check automatically', 'At start, every 6 hours and when you open Seek', s.check_updates, () => save((n) => (n.check_updates = !n.check_updates)))]),
    );
    renderUpdate();

    // Index
    $('roots').replaceChildren(
      ...s.index.roots.map((path, i) => {
        const row = el('div', 'root');
        row.appendChild($('icon-folder').content.cloneNode(true));
        row.appendChild(el('span', 'root-path', path === '~' ? '~ (home)' : path));
        const x = el('button', 'remove', '×');
        x.type = 'button';
        x.setAttribute('aria-label', 'Remove location');
        x.addEventListener('click', () => save((n) => n.index.roots.splice(i, 1)));
        row.appendChild(x);
        return row;
      }),
    );
    // Redraw the chips only: the add field stays put, so typing focus survives saves.
    for (const c of $('skips').querySelectorAll('.chip')) c.remove();
    if (skipInput.parentNode !== $('skips')) $('skips').appendChild(skipInput);
    // Built in, so it has a lock where the other chips have a remove button.
    const git = el('span', 'chip locked', '.git contents');
    git.title = 'Built in: each .git shows as one result and Seek never looks inside it';
    git.insertAdjacentHTML('beforeend', LOCK_SVG);
    skipInput.before(
      git,
      ...s.index.skip.map((k, i) => {
        const chip = el('span', 'chip', k);
        if ((st.lockedSkip || []).some((r) => r.trim().toLowerCase() === k.trim().toLowerCase())) {
          chip.title = 'Set by your administrator';
          chip.classList.add('locked');
          return chip;
        }
        const x = el('button', 'x', '×');
        x.type = 'button';
        x.setAttribute('aria-label', 'Stop skipping ' + k);
        x.addEventListener('click', () => save((n) => n.index.skip.splice(i, 1)));
        chip.appendChild(x);
        return chip;
      }),
    );
    $('reindex').disabled = !!st.status.scanning;
    $('index-opts').replaceChildren(...INDEX_OPTS.map(([id, label, sub]) => toggle(id, label, optSub(id, sub), s.index[id], () => save((n) => (n.index[id] = !n.index[id])))));
    renderStatus();

    // Look and feel
    $('themes').replaceChildren(...THEMES.map(([id, label]) => pill(label, s.theme === id, () => save((n) => (n.theme = id)))));
    $('densities').replaceChildren(...DENSITIES.map(([id, label]) => pill(label, s.density === id, () => save((n) => (n.density = id)))));
    $('accents').replaceChildren(
      ...SeekTheme.ACCENTS.map(([name, hex]) => {
        const b = el('button', 'swatch' + (s.accent.toLowerCase() === hex ? ' on' : ''));
        b.type = 'button';
        b.style.background = hex;
        b.setAttribute('aria-label', name);
        b.title = name;
        b.addEventListener('click', () => save((n) => (n.accent = hex)));
        return b;
      }),
      customSwatch(s),
      ...(s.custom_accent ? [resetCustomButton(s)] : []),
    );
    renderBranding();
    renderIndexPath();
    const light = SeekTheme.isLight(s.theme);
    $('pv').classList.toggle('light', light);
    const rowH = DENSITIES.find((d) => d[0] === s.density)[2];
    $('pv-rows').replaceChildren(
      ...['Quarterly report.pdf', 'reports', 'Report draft.docx'].map((label, i) => {
        const r = el('div', 'pv-row' + (i === 0 ? ' first' : ''));
        r.style.height = rowH + 'px';
        const name = el('span');
        // The query "report", highlighted the way the launcher does it.
        for (const part of label.split(/(report)/i)) name.append(/^report$/i.test(part) ? el('b', 'pv-hl', part) : part);
        r.append(el('span', 'pv-dot'), name);
        return r;
      }),
    );
  }

  // Any colour (design: the "···" swatch). It keeps the last custom colour, filled in,
  // while a preset is picked; Reset forgets it. Dragging previews live; the colour is
  // saved when the picker closes.
  function customSwatch(s) {
    const custom = s.custom_accent;
    const on = !!custom && s.accent.toLowerCase() === custom.toLowerCase();
    const wrap = el('label', 'custom-swatch' + (custom ? ' set' : '') + (on ? ' on' : ''));
    wrap.title = 'Custom colour';
    wrap.style.background = custom || '#1b1a17';
    wrap.innerHTML = '<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="2"></circle><circle cx="12" cy="12" r="2"></circle><circle cx="19" cy="12" r="2"></circle></svg>';
    const input = el('input');
    input.type = 'color';
    input.value = (custom || s.accent).toLowerCase();
    input.setAttribute('aria-label', 'Custom accent colour');
    input.addEventListener('input', () => document.documentElement.style.setProperty('--accent', input.value));
    input.addEventListener('change', () => save((n) => (n.accent = n.custom_accent = input.value)));
    // A click on an already-chosen custom colour selects it again before opening the picker.
    input.addEventListener('click', () => {
      if (custom && !on) save((n) => (n.accent = custom));
    });
    wrap.appendChild(input);
    return wrap;
  }
  function resetCustomButton(s) {
    const b = el('button', 'btn-reset', 'Reset');
    b.type = 'button';
    b.addEventListener('click', () =>
      save((n) => {
        if (n.accent.toLowerCase() === s.custom_accent.toLowerCase()) n.accent = SeekTheme.ACCENTS[0][1];
        n.custom_accent = '';
      }),
    );
    return b;
  }

  // Branding: logo (also the tray and window icon) and company name for the launcher header.
  let iconShown = null;
  async function renderBranding() {
    const s = st.settings;
    const name = $('brand-name');
    if (document.activeElement !== name) name.value = s.brand_name || '';
    const path = s.icon || '';
    $('reset-icon').hidden = !path;
    $('pick-icon').classList.toggle('set', !!path);
    if (path === iconShown) return;
    iconShown = path;
    const data = path ? await invoke('icon_data').catch(() => null) : null;
    if (iconShown !== path) return;
    $('icon-img').hidden = !data;
    $('icon-default').hidden = !!data;
    if (data) $('icon-img').src = data;
  }
  $('brand-name').addEventListener('change', (e) => save((n) => (n.brand_name = e.target.value.trim())));
  $('brand-name').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') e.target.blur();
    if (e.key === 'Escape') {
      e.stopPropagation(); // don't close Settings
      e.target.value = st.settings.brand_name || '';
      e.target.blur();
    }
  });

  // Store index in: full path; Enter or leaving the field moves the index there.
  function renderIndexPath() {
    const f = $('index-path');
    if (document.activeElement !== f) f.value = st.indexDir || '';
    $('reset-index').hidden = !st.settings.index.dir;
  }
  function indexError(msg) {
    $('index-hint').classList.add('error');
    $('index-hint').firstChild.textContent = msg + ' ';
    $('index-path').classList.add('bad');
  }
  function clearIndexError() {
    $('index-hint').classList.remove('error');
    $('index-hint').firstChild.textContent = 'Moving it moves the index files there; nothing is re-read. ';
    $('index-path').classList.remove('bad');
  }
  function setIndexDir(dir) {
    clearIndexError();
    save((n) => (n.index.dir = dir === st.defaultIndexDir ? '' : dir), indexError);
  }
  $('index-path').addEventListener('change', (e) => {
    const v = e.target.value.trim();
    if (v && v !== st.indexDir) setIndexDir(v);
  });
  $('index-path').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') e.target.blur();
    if (e.key === 'Escape') {
      e.stopPropagation();
      e.target.value = st.indexDir || '';
      clearIndexError();
      e.target.blur();
    }
  });
  $('reset-index').addEventListener('click', () => setIndexDir(st.defaultIndexDir));
  $('pick-icon').addEventListener('click', async () => {
    $('icon-error').textContent = '';
    try {
      const p = await invoke('pick_icon');
      if (p) save((n) => (n.icon = p));
    } catch (e) {
      $('icon-error').textContent = String(e);
    }
  });
  $('reset-icon').addEventListener('click', (e) => {
    e.preventDefault();
    save((n) => (n.icon = ''));
  });

  // Keep the "Follow system" preview in step when the OS switches light/dark.
  matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => {
    if (st && st.settings.theme === 'system') render();
  });
  // Saved from elsewhere (the launcher's Ctrl+G grouping, …): show it, or the next
  // save here would send the old value back. Our own saves answer for themselves.
  listen('seek://settings', (e) => {
    if (st && saving === 0) {
      st.settings = e.payload;
      render();
    }
  });
  listen('seek://system-theme', (e) => {
    SeekTheme.system = e.payload;
    if (st) render();
  });
  if (window.__TAURI__) {
    invoke('system_theme').then((t) => {
      SeekTheme.system = t;
      if (st) render();
    });
  }

  // Start at login lives in the OS start-up list, not in settings.toml.
  async function flipAutostart() {
    const want = !st.autostart;
    const my = ++autostartSeq;
    autostartPending++;
    st.autostart = want; // optimistic
    render();
    try {
      const actual = await invoke('set_autostart', { enabled: want });
      if (my === autostartSeq) st.autostart = actual;
      showSaved(); // clears an earlier start-up error
    } catch (e) {
      if (my === autostartSeq) st.autostart = !want;
      $('saved').className = 'saved error';
      $('saved').textContent = String(e);
    } finally {
      autostartPending--;
    }
    render();
  }

  // "Always skip": type a name, path or wildcard and press Enter.
  const skipInput = el('input', 'chip-add');
  skipInput.type = 'text';
  skipInput.placeholder = '+ name, path or *.ext';
  skipInput.setAttribute('aria-label', 'Add something to always skip');
  skipInput.spellcheck = false;
  skipInput.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      e.stopPropagation(); // don't close Settings
      skipInput.value = '';
      skipInput.blur();
      return;
    }
    if (e.key !== 'Enter') return;
    const v = skipInput.value.trim();
    skipInput.value = '';
    if (v && !st.settings.index.skip.some((k) => k.toLowerCase() === v.toLowerCase())) {
      save((n) => n.index.skip.push(v));
    }
  });

  function renderStatus() {
    const s = st.status;
    $('reindex').disabled = !!s.scanning;
    const w = $('watch');
    if (s.scanning) {
      w.className = 'watch busy';
      $('watch-text').textContent = s.scanned ? 'Indexing… ' + fmt(s.scanned) + ' items' : 'Indexing…';
    } else if (s.watching) {
      w.className = 'watch';
      $('watch-text').textContent = 'Watching for changes';
    } else {
      w.className = 'watch off';
      $('watch-text').textContent = 'Not watching';
    }
    const stats = [[fmt(s.indexed), 'Items'], [fmt(s.apps), 'Apps']];
    if (st.settings.index.contents) stats.push([fmt(s.content_docs), s.content_building ? 'Documents…' : 'Documents']);
    stats.push([s.memory_mb + ' MB', 'Index size']);
    if (s.last_scan_ms) stats.push([(s.last_scan_ms / 1000).toFixed(1) + ' s', s.last_scan_quick ? 'Quick re-index' : 'Full scan']);
    $('stats').replaceChildren(
      ...stats.map(([n, label]) => {
        const d = el('div', 'stat');
        d.append(el('b', null, n), el('span', null, label));
        return d;
      }),
    );
    // Over the limit: say so, instead of silently not finding text in old documents.
    $('stats-note').textContent = st.settings.index.contents && s.content_left_out ? fmt(s.content_left_out) + ' older documents found by name only' : '';
    // Drives come and go while Settings is open; update the line in place (keeps focus).
    const ext = $('index-opts').querySelector('[data-id="external"] .switch-sub');
    if (ext && !(st.locked || []).includes('external')) ext.textContent = optSub('external', INDEX_OPTS.find((o) => o[0] === 'external')[2]);
  }

  // Hotkey recorder (same rules as the design).
  const rec = $('recorder');
  rec.addEventListener('click', () => {
    recording = true;
    hint = null;
    render();
  });
  rec.addEventListener('blur', () => {
    recording = false;
    render();
  });
  rec.addEventListener('keydown', (e) => {
    if (!recording) return;
    e.preventDefault();
    // Escape cancels recording (and must not also close Settings).
    if (e.key === 'Escape') {
      e.stopPropagation();
      recording = false;
      render();
      return;
    }
    if (['Control', 'Shift', 'Alt', 'Meta'].includes(e.key)) return;
    const c = [];
    if (e.ctrlKey) c.push('Ctrl');
    if (e.metaKey) c.push(st.platform === 'macos' ? 'Cmd' : 'Win');
    if (e.altKey) c.push('Alt');
    if (e.shiftKey) c.push('Shift');
    // Use the physical key so Shift/Alt don't change what is recorded.
    const key = e.code.startsWith('Key') ? e.code.slice(3) : e.code.startsWith('Digit') ? e.code.slice(5) : e.key === ' ' ? 'Space' : e.key.length === 1 ? e.key.toUpperCase() : e.key;
    c.push(key);
    recording = false;
    save((n) => (n.hotkey = c));
  });

  $('add-root').addEventListener('click', async () => {
    const p = await invoke('pick_folder');
    if (p && !st.settings.index.roots.includes(p)) save((n) => n.index.roots.push(p));
  });
  $('reindex').addEventListener('click', () => {
    $('reindex').disabled = true;
    invoke('rescan', { full: false });
  });
  $('full-reindex').addEventListener('click', (e) => {
    e.preventDefault();
    // Also while a scan runs: it starts that scan over, which frees one stuck on a drive.
    $('reindex').disabled = true;
    invoke('rescan', { full: true });
  });
  $('open-index').addEventListener('click', (e) => {
    e.preventDefault();
    invoke('open_index_folder');
  });
  $('back').addEventListener('click', (e) => {
    e.preventDefault();
    invoke('close_settings');
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && !recording && !['INPUT'].includes(document.activeElement?.tagName)) invoke('close_settings');
  });

  // Task Manager → Startup apps can change start-up while Settings is open.
  window.addEventListener('focus', async () => {
    if (!st) return;
    const seqAtRequest = autostartSeq;
    const fresh = await invoke('get_state');
    if (autostartPending === 0 && seqAtRequest === autostartSeq && fresh.autostart !== st.autostart) {
      st.autostart = fresh.autostart;
      render();
    }
  });

  listen('seek://status', (e) => {
    if (!st) return;
    st.status = e.payload;
    renderStatus();
  });

  // Info icons next to the fixed labels; the switches add their own in toggle().
  for (const l of document.querySelectorAll('[data-info]')) l.appendChild(info(l.dataset.info));

  // One shared tooltip, placed by script: the cards scroll and would clip a CSS-only one.
  const tip = $('tip');
  function showTip(icon) {
    tip.textContent = icon.dataset.tip;
    tip.hidden = false;
    const r = icon.getBoundingClientRect();
    const t = tip.getBoundingClientRect();
    const left = Math.min(Math.max(8, r.left + r.width / 2 - t.width / 2), innerWidth - t.width - 8);
    const below = r.bottom + 8;
    const top = below + t.height > innerHeight - 8 ? r.top - t.height - 8 : below;
    tip.style.left = left + 'px';
    tip.style.top = Math.max(8, top) + 'px';
  }
  const hideTip = () => (tip.hidden = true);
  document.addEventListener('mouseover', (e) => {
    const i = e.target.closest('.info');
    if (i) showTip(i);
  });
  document.addEventListener('mouseout', (e) => {
    const i = e.target.closest('.info');
    if (i && !i.contains(e.relatedTarget)) hideTip();
  });
  document.addEventListener('focusin', (e) => {
    if (e.target.classList.contains('info')) showTip(e.target);
  });
  document.addEventListener('focusout', (e) => {
    if (e.target.classList.contains('info')) hideTip();
  });
  document.addEventListener('scroll', hideTip, true);
  // A click on the icon only explains: it must not flip the switch or focus the field.
  document.addEventListener(
    'click',
    (e) => {
      if (!e.target.closest('.info')) return;
      e.preventDefault();
      e.stopPropagation();
    },
    true,
  );

  // ── Updates & about ───────────────────────────────────────────
  let upd = null; // UpdateStatus from Rust
  let updAt = 0; // when `upd` arrived (for "checked … ago")
  let updProgress = null; // download percentage while installing
  let updFailed = null; // why the last install failed
  function ago(secs) {
    if (secs < 60) return 'just now';
    if (secs < 3600) return Math.floor(secs / 60) + ' min ago';
    const h = Math.floor(secs / 3600);
    return h === 1 ? '1 hour ago' : h + ' hours ago';
  }
  function setUpdate(u) {
    upd = u;
    updAt = Date.now();
    renderUpdate();
  }
  function renderUpdate() {
    if (!upd) return;
    $('ver-name').textContent = 'Seek ' + upd.version;
    const status = $('ver-status');
    const btn = $('ver-action');
    status.replaceChildren();
    let text = '';
    let cls = '';
    let action = null; // [label, primary]
    if (upd.disabled) {
      text = 'Updates are turned off on this computer (disable_updates in settings.toml)';
    } else if (upd.installing || updProgress != null) {
      text = updProgress >= 100 ? 'Restarting…' : `Downloading Seek ${upd.available?.version || ''}… ${updProgress ?? 0}%`;
      cls = 'new';
      action = ['Updating…', true];
    } else if (upd.checking) {
      text = 'Checking for updates…';
      action = ['Checking…', false];
    } else if (upd.available && updFailed) {
      text = `Update failed: ${updFailed}`;
      cls = 'error';
      action = ['Try again', true];
    } else if (upd.available) {
      text = `Seek ${upd.available.version} is available`;
      cls = 'new';
      action = [upd.available.canInstall ? 'Update now' : 'Download', true];
    } else if (upd.error) {
      text = `Couldn't check: ${upd.error}`;
      cls = 'error';
      action = ['Try again', false];
    } else if (upd.checkedSecsAgo != null) {
      text = 'Up to date · checked ' + ago(upd.checkedSecsAgo + Math.floor((Date.now() - updAt) / 1000));
      cls = 'ok';
      action = ['Check now', false];
    } else {
      text = 'Not checked yet';
      action = ['Check now', false];
    }
    status.className = 'ver-status' + (cls ? ' ' + cls : '');
    status.append(text);
    if (upd.available && !upd.disabled) {
      const notes = el('a', 'link', "What's new");
      notes.href = '#';
      notes.addEventListener('click', (e) => {
        e.preventDefault();
        invoke('open_link', { which: 'releases' });
      });
      status.append(notes);
    }
    btn.hidden = !action;
    if (action) {
      btn.textContent = action[0];
      btn.className = 'reindex' + (action[1] ? ' primary' : '');
      btn.disabled = action[0].endsWith('…');
    }
  }
  $('ver-action').addEventListener('click', async () => {
    if (!upd || upd.disabled) return;
    if (upd.available) {
      updFailed = null;
      if (upd.available.canInstall) updProgress = 0;
      renderUpdate();
      try {
        await invoke('install_update');
      } catch (e) {
        updProgress = null;
        updFailed = String(e);
        renderUpdate();
      }
      return;
    }
    updFailed = null;
    setUpdate({ ...upd, checking: true, error: null });
    try {
      setUpdate(await invoke('check_updates_now'));
    } catch (e) {
      setUpdate({ ...upd, checking: false, error: String(e) });
    }
  });
  for (const [id, which] of [['link-author', 'author'], ['link-project', 'project']]) {
    $(id).addEventListener('click', (e) => {
      e.preventDefault();
      invoke('open_link', { which });
    });
  }
  listen('seek://update-status', (e) => setUpdate(e.payload));
  listen('seek://update-progress', (e) => {
    updProgress = e.payload;
    renderUpdate();
  });
  setInterval(renderUpdate, 30000); // keeps "checked … ago" current
  invoke('get_update_status').then(setUpdate);

  invoke('get_state').then((s) => {
    st = s;
    $('saved').textContent = 'Saved instantly to ' + st.settingsFile;
    render();
  });
})();
