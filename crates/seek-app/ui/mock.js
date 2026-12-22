// Bridge to the Rust backend. Outside the app (plain browser) it falls back to the
// design's sample data so the UI can be previewed and checked against the design.
(() => {
  if (window.__TAURI__) {
    const core = window.__TAURI__.core;
    window.Seek = { invoke: core.invoke, listen: window.__TAURI__.event.listen, fileSrc: (p) => core.convertFileSrc(p, 'seekfile'), mock: false };
    return;
  }
  document.documentElement.classList.add('preview-page');

  const items = [
    { name: 'Invoice-2026-11.pdf', dir: '~/Documents/Finance/2026', kind: 'file', ext: 'PDF', size: '214 KB', mod: 'Today, 09:12' },
    { name: 'invoices', dir: '~/Documents/Finance', kind: 'folder', ext: '', size: '48 items', mod: 'Yesterday' },
    { name: 'Inventory.xlsx', dir: '~/Work/Shop/stock', kind: 'file', ext: 'XLSX', size: '1.2 MB', mod: '3 Dec 2026' },
    // Repositories: one `.git` result each, shown under the repository's name.
    { name: 'billing', dir: '~/RiderProjects/billing', path: '~/RiderProjects/billing/.git', kind: 'folder', ext: 'GIT', size: '—', mod: 'Today, 08:31', git: 'repo', hidden: true, match: '.git invoice billing' },
    { name: 'invoice-pdf', dir: '~/RiderProjects/billing/lib/invoice-pdf', path: '~/RiderProjects/billing/lib/invoice-pdf/.git', kind: 'file', ext: 'GIT', size: '—', mod: '2 Dec 2026', git: 'submodule', hidden: true, match: '.git invoice' },
    // A repository on a PC without git: Quick Look falls back to recent activity.
    { name: 'inventory-scripts', dir: '~/Work/Shop/inventory-scripts', path: '~/Work/Shop/inventory-scripts/.git', kind: 'folder', ext: 'GIT', size: '—', mod: '19 Nov 2026', git: 'repo', hidden: true, match: '.git inventory' },
    // Hidden entries, as returned when "Include hidden files" is on.
    { name: '.invoices.db', dir: '~/Documents/Finance', kind: 'file', ext: 'DB', size: '2.4 MB', mod: 'Today, 08:47', hidden: true },
    { name: '.invoice-drafts', dir: '~/Documents/Finance', kind: 'folder', ext: '', size: '6 items', mod: '2 Dec 2026', hidden: true },
    { name: 'invite-list.md', dir: '~/Notes/party', kind: 'file', ext: 'MD', size: '3 KB', mod: '28 Nov 2026' },
    { name: 'Invoice template.docx', dir: '~/Templates', kind: 'file', ext: 'DOCX', size: '88 KB', mod: '12 Oct 2026' },
    { name: 'InvoiceService.cs', dir: '~/RiderProjects/billing/src/Services', kind: 'file', ext: 'CS', size: '9 KB', mod: '2 Dec 2026' },
    { name: 'Inventor Projects', dir: '~/Design', kind: 'folder', ext: '', size: '212 items', mod: '19 Nov 2026' },
    { name: 'Invoices 2025', dir: '/Volumes/Archive/Finance', kind: 'folder', ext: '', size: '311 items', mod: '2 Jan 2026' },
    { name: 'Spotlight notes.txt', dir: '~/Desktop', kind: 'file', ext: 'TXT', size: '1 KB', mod: 'Today, 05:20' },
    { name: 'Terminal', dir: '/System/Applications/Utilities', kind: 'app', ext: 'APP', size: '—', mod: '—' },
    { name: 'Downloads', dir: '~', kind: 'folder', ext: '', size: '1,204 items', mod: 'Today' },
    { name: 'speaker-crossover.frd', dir: '~/Audio/measurements', kind: 'file', ext: 'FRD', size: '40 KB', mod: '30 Nov 2026' },
    { name: 'Visual Studio Code', dir: '/Applications', kind: 'app', ext: 'APP', size: '—', mod: '—' },
    { name: 'Invisible files guide.pdf', dir: '~/Documents/Manuals', kind: 'file', ext: 'PDF', size: '640 KB', mod: '4 Sep 2026' },
    // Copies: same name and size somewhere else.
    { name: 'Invoice-2026-11.pdf', dir: '~/Downloads', kind: 'file', ext: 'PDF', size: '214 KB', mod: 'Today, 09:10' },
    { name: 'Invoice-2026-11.pdf', dir: '~/Desktop/to sort', kind: 'file', ext: 'PDF', size: '214 KB', mod: 'Yesterday' },
    { name: 'SetupTool.exe', dir: '~/Downloads', kind: 'file', ext: 'EXE', size: '4.1 MB', mod: 'Today, 08:02' },
    { name: 'Inventory.xlsx', dir: '~/Downloads', kind: 'file', ext: 'XLSX', size: '1.2 MB', mod: '1 Dec 2026' },
    // For the Exclude pill: `inv -backup` drops these.
    { name: 'invoices-backup.zip', dir: '~/Backup', kind: 'file', ext: 'ZIP', size: '18 MB', mod: '1 Nov 2026' },
    { name: 'Inventory.xlsx', dir: '~/Backup/2025', kind: 'file', ext: 'XLSX', size: '1.1 MB', mod: '3 Jan 2026' },
  ].map((it) => ({ ...it, path: it.path || it.dir + '/' + it.name, bytes: toBytes(it.size) }));
  function toBytes(s) {
    const m = /^([\d.]+) (bytes|KB|MB|GB)$/.exec(s);
    return m ? Math.round(parseFloat(m[1]) * { bytes: 1, KB: 1024, MB: 1024 ** 2, GB: 1024 ** 3 }[m[2]]) : 0;
  }

  // Sample repository history: [hash, parents' rows, refs, message, author, when, lane, top, joins, outs, pass].
  const R = (name, kind) => ({ name, kind });
  const gitLog = [
    ['9f2c1ab', [R('main', 'head'), R('origin/main', 'remote')], 'Round VAT per line, not per invoice', 'Marco Peters', 'Today, 08:31', 0, false, [], [0], []],
    ['41d07e3', [], "Merge branch 'feature/credit-notes'", 'Marco Peters', 'Yesterday, 17:02', 0, true, [], [0, 1], [], true],
    ['c81b6f0', [R('origin/feature/credit-notes', 'remote')], 'Credit notes reference the original invoice', 'Sanne de Vries', 'Yesterday, 16:40', 1, true, [], [1], [0]],
    ['7ae93d2', [], 'Add CreditNote entity and migration', 'Sanne de Vries', 'Yesterday, 11:15', 1, true, [], [1], [0]],
    ['e03f5b9', [R('feature/pdf-layout', 'branch')], 'Try a two-column invoice layout', 'Marco Peters', '9 Dec 2026', 2, false, [], [2], [0, 1]],
    ['2b6a4c8', [], 'Fix due date when the invoice date is the 31st', 'Marco Peters', '8 Dec 2026', 0, true, [], [0], [1, 2]],
    ['d5590aa', [R('v2.3.0', 'tag')], 'Release 2.3.0', 'Marco Peters', '5 Dec 2026', 0, true, [1, 2], [0], []],
    ['66c0e17', [], 'InvoiceService: number invoices per year', 'Sanne de Vries', '4 Dec 2026', 0, true, [], [0], []],
    ['0a14f72', [], 'Initial commit', 'Marco Peters', '1 Dec 2026', 0, true, [], [], []],
  ].map(([hash, refs, message, author, when, lane, top, joins, outs, pass, merge]) => ({ hash, refs, message, author, when, lane, top, joins, outs, pass, ...(merge ? { merge: true } : {}) }));
  const gitSummary = (it) => it.git === 'submodule'
    ? { branch: '3f9a1c0', detached: true, remote: 'github.com/acme/invoice-pdf', last_commit: '', recent: [{ hash: '3f9a1c0', when: '2 Dec 2026', author: 'Marco Peters', message: 'checkout: moving from main to 3f9a1c0' }] }
    : { branch: 'main', remote: it.name === 'billing' ? 'github.com/mpeters/billing' : '', last_commit: gitLog[0].when, recent: gitLog.slice(0, 4).map((c) => ({ hash: c.hash, when: c.when, author: c.author, message: 'commit: ' + c.message })) };
  function gitQuickLook(it) {
    const s = gitSummary(it);
    const head = { type: 'git', branch: s.branch, ...(s.detached ? { detached: true } : {}), remote: s.remote, last_commit: s.last_commit };
    if (it.name === 'billing') return { ...head, commits: gitLog, total: 214, graph: true };
    // No git program (or a network folder): recent activity as a plain list, with the reason.
    return { ...head, commits: s.recent.map((e) => ({ ...e, refs: [], lane: 0, top: false, joins: [], outs: [], pass: [] })), total: null, graph: false, note: 'Git is not installed: showing recent activity instead of the commit graph' };
  }

  // Stands in for the page thumbnail Windows gives for a PDF.
  const pageSvg = (title) => 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 210 297"><rect width="210" height="297" fill="#fff"/><rect x="20" y="22" width="44" height="14" rx="2" fill="#f2b35a"/><text x="20" y="62" font-family="Georgia,serif" font-size="13" fill="#222">${title}</text>${[...Array(16)].map((_, i) => `<rect x="20" y="${78 + i * 12}" width="${i % 5 === 4 ? 90 : 170 - (i * 13) % 30}" height="3" fill="#c9c5bb"/>`).join('')}<rect x="20" y="276" width="60" height="3" fill="#e3dfd6"/></svg>`);
  const pageImages = { 'Invisible files guide.pdf': pageSvg('Invisible files guide') };

  const previews = {
    'Invoice-2026-11.pdf': { type: 'text', text: 'INVOICE  2026-11\n\nBill to: Acme B.V.\nKeizersgracht 12, Amsterdam\n\nDescription                Qty     Amount\nSpeaker crossover design     1   € 1.250,00\nMeasurement session          2     € 480,00\n\nSubtotal                         € 1.730,00\nVAT 21%                            € 363,30\nTotal                            € 2.093,30\n\nPayment within 14 days.' },
    'invite-list.md': { type: 'text', text: '# Party invite list\n\n- [x] Anna\n- [x] Bram\n- [ ] Chris\n- [ ] Dewi\n\nBring: snacks, speakers, cables' },
    'InvoiceService.cs': { type: 'text', text: 'namespace Billing.Services;\n\npublic sealed class InvoiceService(IInvoiceRepository repo)\n{\n    public async Task<Invoice> CreateAsync(Order order)\n    {\n        var invoice = Invoice.From(order);\n        await repo.AddAsync(invoice);\n        return invoice;\n    }\n}' },
    invoices: { type: 'folder', children: [['2024', 1], ['2025', 1], ['2026', 1], ['Invoice-2026-01.pdf', 0], ['Invoice-2026-02.pdf', 0], ['Invoice-2026-03.pdf', 0], ['Invoice-2026-04.pdf', 0], ['summary.xlsx', 0]].map(([name, folder]) => ({ name, folder: !!folder })) },
  };

  const state = {
    settings: {
      hotkey: ['Ctrl', 'Space'], theme: 'dark', accent: '#f2b35a', density: 'comfortable',
      fuzzy: true, regex: true, recency: true, preview: true, clear_on_close: false, confirm_run: true, check_updates: true, group: 'none', icon: '', brand_name: '', custom_accent: '',
      index: { roots: ['C:\\', 'D:\\'], skip: ['node_modules', 'bin/obj', '~/AppData/Local/Temp', '*.tmp', '.ssh', '.aws', 'id_rsa*', '*.pem', '*.pfx', '*.kdbx', 'C:\\Windows', 'C:\\Program Files', 'C:\\Program Files (x86)'], contents: true, hidden: false, external: true, dir: '' },
    },
    settingsFile: '~\\AppData\\Roaming\\Seek\\settings.toml',
    indexDir: 'C:\\Users\\you\\AppData\\Local\\SeekIndex',
    defaultIndexDir: 'C:\\Users\\you\\AppData\\Local\\SeekIndex',
    status: { indexed: 412803, scanning: false, scanned: 0, watching: true, content_docs: 18244, content_building: false, apps: 143, last_scan_ms: 6120, memory_mb: 46.2, roots: ['~', 'D:\\', 'L:\\', 'Z:\\'], drives: ['L:\\', 'Z:\\'] },
    platform: 'windows',
    autostart: true,
    version: '0.8.0',
    // Preview-only: ?policy=1 shows the Settings window on a PC with a policy.toml.
    locked: new URLSearchParams(location.search).get('policy') ? ['confirm_run', 'external'] : [],
    lockedSkip: new URLSearchParams(location.search).get('policy') ? ['*.tmp'] : [],
  };
  // Preview-only: ?indexing=1 shows the launcher while the indexer is running.
  if (new URLSearchParams(location.search).get('indexing')) Object.assign(state.status, { scanning: true, indexed: 128442, scanned: 128442 });
  const listeners = {};
  const emit = (ev, payload) => (listeners[ev] || []).forEach((cb) => cb({ payload }));

  async function invoke(cmd, args = {}) {
    switch (cmd) {
      case 'search': {
        // The engine's query words, roughly: `-x` leaves out, `.pdf` is a type, `/re/` a regex,
        // `a*.pdf` a wildcard and `a+b` two words.
        const wild = (w) => w.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.');
        const words = args.q.trim().split(/\s+/).filter(Boolean)
          .flatMap((w) => (w[0] !== '-' && w.split('+').every(Boolean) ? w.split('+') : [w]))
          .map((w) => (!/[*?]/.test(w) || w[0] === '/' ? w : w[0] === '-' ? '-/' + wild(w.slice(1)) + '/' : '/' + wild(w) + '/'));
        const isRe = (w) => w.length > 2 && w.startsWith('/') && w.endsWith('/') && (state.settings.regex || /[*?]/.test(args.q));
        const notRes = words.filter((w) => w.startsWith('-/')).map((w) => new RegExp(w.slice(2, -1), 'i'));
        const res = words.filter(isRe).map((w) => { try { return new RegExp(w.slice(1, -1), 'i'); } catch { return /$^/; } });
        const plain = words.filter((w) => !isRe(w) && !w.startsWith('-/')).map((w) => w.toLowerCase());
        const excl = plain.filter((w) => w.length > 1 && w[0] === '-').map((w) => w.slice(1));
        const exts = plain.filter((w) => /^\.[a-z0-9]{1,10}$/.test(w)).map((w) => w.slice(1));
        const terms = plain.filter((w) => !(w.length > 1 && w[0] === '-') && !/^\.[a-z0-9]{1,10}$/.test(w));
        const q = terms[0] || '';
        const list = items.filter((it) => {
          if (args.scope === 'recent' && !/Today|Yesterday/.test(it.mod)) return false;
          if (args.scope !== 'all' && args.scope !== 'recent' && it.kind !== args.scope) return false;
          const hay = ((it.match || it.name) + ' ' + it.dir).toLowerCase();
          return terms.every((t) => hay.includes(t)) && !excl.some((e) => hay.includes(e))
            && (!exts.length || ((it.kind === 'file' || it.git) && exts.some((e) => it.ext.toLowerCase().startsWith(e))))
            && res.every((r) => r.test(it.name)) && !notRes.some((r) => r.test(it.name));
        });
        // Same name and size: one result that lists every copy (as the engine does).
        const groups = new Map();
        for (const it of list) {
          const key = it.kind === 'file' ? it.name.toLowerCase() + '|' + it.bytes : it.path;
          if (groups.has(key)) groups.get(key).push(it);
          else groups.set(key, [it]);
        }
        const copiesOf = new Map([...groups.values()].filter((g) => g.length > 1).map((g) => [g[0], g.map((c) => ({ path: c.path, dir: c.dir, modified: c.mod }))]));
        const hits = [...groups.values()].map((g) => g[0]).map((it) => {
          const at = q ? it.name.toLowerCase().indexOf(q) : -1;
          return { path: it.path, name: it.name, dir: it.dir, kind: it.kind, ext: it.ext, hl: at >= 0 ? [[at, at + q.length]] : [], content: false, size: it.kind === 'file' ? it.bytes : 0, ...(copiesOf.has(it) ? { copies: copiesOf.get(it) } : {}), ...(it.hidden ? { hidden: true } : {}), ...(it.git ? { git: it.git, hl: [] } : {}) };
        });
        return { total: hits.length, hits, dup_sets: copiesOf.size, micros: 900 };
      }
      case 'details': {
        const it = items.find((i) => i.path === args.path);
        await new Promise((r) => setTimeout(r, 30));
        return {
          badge: it.kind === 'folder' ? '/' : it.ext || '·',
          kind_label: { file: 'Document', folder: 'Folder', app: 'Application' }[it.kind],
          size: it.size, modified: it.mod,
          preview: state.settings.preview && previews[it.name] ? previews[it.name] : { type: 'none' },
          // Document pages are drawn as paper: text here, a real page image where Windows has one.
          ...(state.settings.preview && /\.(pdf|docx)$/i.test(it.name) && (previews[it.name] || pageImages[it.name]) ? { paper: true, ...(pageImages[it.name] ? { preview: { type: 'image', src: pageImages[it.name] } } : {}) } : {}),
          ...(it.git ? { badge: 'GIT', kind_label: 'Git repository', git: gitSummary(it) } : {}),
        };
      }
      case 'quick_look': {
        const it = items.find((i) => i.path === args.path);
        await new Promise((r) => setTimeout(r, 40));
        if (it.kind === 'app') return { type: 'none', badge: 'APP' };
        if (it.git) return gitQuickLook(it);
        if (it.name === 'Invoice template.docx') return { type: 'doc', truncated: false, blocks: [
          { t: 'h', level: 1, runs: [{ text: 'Invoice' }] },
          { t: 'p', runs: [{ text: 'Acme Audio B.V.', b: true }, { text: '\nKeizersgracht 12, Amsterdam' }] },
          { t: 'h', level: 2, runs: [{ text: 'Bill to' }] },
          { t: 'p', runs: [{ text: '[Customer name]', i: true }, { text: '\n[Address]' }] },
          { t: 'table', header: true, rows: [['Description', 'Qty', 'Price', 'Total'], ['Bookshelf speaker kit', '2', '€ 349.00', '€ 698.00'], ['Crossover board', '2', '€ 59.00', '€ 118.00'], ['', '', 'Total', '€ 816.00']] },
          { t: 'h', level: 2, runs: [{ text: 'Payment terms' }] },
          { t: 'p', list: 1, runs: [{ text: 'Pay within ' }, { text: '14 days', b: true }, { text: ' of the invoice date.' }] },
          { t: 'p', list: 1, runs: [{ text: 'Quote the invoice number with your payment.' }] },
          { t: 'p', list: 2, runs: [{ text: 'IBAN NL00 BANK 0123 4567 89', u: true }] },
        ] };
        if (it.name === 'Inventory.xlsx') return { type: 'doc', truncated: false, blocks: [
          { t: 'section', title: 'Stock' },
          { t: 'table', header: true, rows: [['SKU', 'Item', 'In stock', 'Reorder at', 'Unit price'], ['SP-104', 'Woofer 6.5"', '42', '20', '64.5'], ['SP-221', 'Tweeter 1"', '18', '20', '38'], ['CX-010', 'Crossover board', '7', '10', '59'], ['CB-300', 'Cabinet kit, oak', '12', '5', '129'], ['WR-002', 'Speaker wire, 10 m', '96', '30', '12.95']] },
          { t: 'section', title: 'Suppliers' },
          { t: 'table', header: true, rows: [['Supplier', 'Country', 'Lead time (days)'], ['SB Acoustics', 'Indonesia', '35'], ['Visaton', 'Germany', '10']] },
        ] };
        const p = previews[it.name];
        if (p && p.type === 'text') return { type: 'text', text: (p.text + '\n\n').repeat(it.name.endsWith('.cs') ? 1 : 3), truncated: false, mono: !/\.(pdf|docx)$/.test(it.name) };
        if (p && p.type === 'folder') return { type: 'folder', total: 48, children: p.children.map((c) => ({ ...c, size: c.folder ? '' : '214 KB' })) };
        return { type: 'none', badge: it.kind === 'folder' ? '/' : it.ext || '·' };
      }
      case 'get_state': return structuredClone(state);
      case 'set_settings': {
        if (args.settings.hotkey.join('+') === 'Alt+Space') throw 'That combination is already used by another app — try another';
        const dir = args.settings.index.dir;
        if (dir && !/^([A-Za-z]:\\|\/|\\\\)/.test(dir)) throw 'can\'t store the index in ' + dir + ': use a full path, such as D:\\SeekIndex';
        state.settings = structuredClone(args.settings);
        state.indexDir = dir || state.defaultIndexDir;
        emit('seek://settings', state.settings);
        return structuredClone(state);
      }
      case 'set_autostart': {
        // Preview-only test switches: ?slowAutostart=ms delays the reply, ?failAutostart=1 fails the first call.
        const qs = new URLSearchParams(location.search);
        await new Promise((r) => setTimeout(r, Number(qs.get('slowAutostart') || 0)));
        if (qs.get('failAutostart') && !state.failedOnce) {
          state.failedOnce = true;
          throw 'Could not change start-up setting: Access is denied. (os error 5)';
        }
        state.autostart = args.enabled;
        return state.autostart;
      }
      case 'pick_folder': return '~\\Music';
      case 'pick_icon': return null;
      case 'icon_data': return null;
      case 'open_index_folder': return null;
      case 'rescan': return null;
      // Preview-only: ?update=1 shows the new-version notice.
      case 'update_info': return new URLSearchParams(location.search).get('update') ? { version: '0.8.0', url: '#', canInstall: true } : null;
      case 'install_update': {
        for (let p = 0; p <= 100; p += 20) {
          await new Promise((r) => setTimeout(r, 250));
          emit('seek://update-progress', p);
        }
        return null;
      }
      case 'just_updated': return false;
      case 'get_update_status': {
        const qs = new URLSearchParams(location.search);
        return {
          version: state.version, disabled: !!qs.get('disabled'), checking: false, installing: false,
          checkedSecsAgo: qs.get('fresh') ? null : 1260,
          available: qs.get('update') ? { version: '0.8.0', url: '#', canInstall: true } : null,
          error: qs.get('offline') ? 'could not reach GitHub: Connection refused' : null,
        };
      }
      case 'check_updates_now': {
        await new Promise((r) => setTimeout(r, 600));
        return { version: state.version, disabled: false, checking: false, installing: false, checkedSecsAgo: 0, available: null, error: null };
      }
      case 'open_item':
        return !args.reveal && !args.confirmed && state.settings.confirm_run && /\.(exe|msi|bat|cmd|ps1|scr|lnk)$/i.test(args.path) && /downloads/i.test(args.path) ? 'This program is in your Downloads folder.' : null;
      case 'open_link': return null;
      case 'copy_path': return null;
      case 'open_with': return null;
      case 'rename_item': {
        const it = items.find((x) => x.path === args.path);
        const name = args.name.trim();
        if (/[\\/:*?"<>|]/.test(name) || !name) throw 'A name can\'t contain \\ / : * ? " < > |';
        if (items.some((x) => x !== it && x.dir === it.dir && x.name.toLowerCase() === name.toLowerCase())) throw `"${name}" already exists`;
        it.name = name;
        it.path = it.dir + '/' + name;
        return it.path;
      }
      case 'recycle_item': {
        const i = items.findIndex((x) => x.path === args.path);
        if (i >= 0) items.splice(i, 1);
        return null;
      }
      case 'open_settings': location.href = 'settings.html'; return null;
      case 'close_settings': location.href = 'index.html'; return null;
      default: return null;
    }
  }
  async function listen(ev, cb) {
    (listeners[ev] ||= []).push(cb);
    return () => {};
  }
  window.Seek = { invoke, listen, fileSrc: (p) => p, mock: true };
})();
