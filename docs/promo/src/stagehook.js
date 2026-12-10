// Stage-only additions to the browser mock: legacy Office files to preview, and a way
// for the recorder to send backend events (indexer status, update) at chosen times.
(() => {
  if (window === window.top && !window.__seekShots) return;
  const LEGACY = [
    { name: 'Budget 1998.xls', dir: '~/Archive/Finance', ext: 'XLS', size: '96 KB', mod: '14 Mar 1998' },
    { name: 'Budget notes.doc', dir: '~/Archive/Finance', ext: 'DOC', size: '41 KB', mod: '2 Feb 1999' },
    { name: 'Budget kickoff.ppt', dir: '~/Archive/Slides', ext: 'PPT', size: '1.8 MB', mod: '9 Jan 2001' },
  ].map((it) => ({ ...it, kind: 'file', path: it.dir + '/' + it.name }));
  const XLS = { type: 'doc', truncated: false, format: 'xlsx', blocks: [
    { t: 'section', title: 'Budget 1998' },
    { t: 'table', header: true, rows: [['Month', 'Speakers sold', 'Revenue', 'Costs', 'Margin'], ['January', '38', '13262', '8120', '38.8%'], ['February', '44', '15356', '9010', '41.3%'], ['March', '51', '17799', '10240', '42.5%'], ['April', '47', '16403', '9875', '39.8%'], ['May', '62', '21638', '12310', '43.1%'], ['June', '58', '20242', '11930', '41.1%'], ['Total', '300', '104700', '61485', '41.3%']] },
    { t: 'section', title: 'Assumptions' },
    { t: 'table', header: true, rows: [['Item', 'Value'], ['Price per pair', '349'], ['Growth per month', '6%']] },
  ] };
  const listeners = {};
  let real = null;
  Object.defineProperty(window, 'Seek', {
    configurable: true,
    get: () => real,
    set: (v) => {
      const inv = v.invoke, lis = v.listen;
      real = { ...v,
        listen: (ev, cb) => { (listeners[ev] ||= []).push(cb); return lis(ev, cb); },
        invoke: async (cmd, args = {}) => {
          const leg = args.path && LEGACY.find((l) => l.path === args.path);
          if (cmd === 'search' && args.q.trim().toLowerCase().startsWith('bud')) {
            const q = args.q.trim().toLowerCase();
            const hits = LEGACY.filter((l) => l.name.toLowerCase().includes(q)).map((l) => ({ path: l.path, name: l.name, dir: l.dir, kind: 'file', ext: l.ext, hl: [[0, q.length]], content: false, size: 1 }));
            return { total: hits.length, hits, dup_sets: 0, micros: 700 };
          }
          if (cmd === 'details' && leg) return { badge: leg.ext, kind_label: 'Document', size: leg.size, modified: leg.mod, preview: { type: 'none' } };
          if (cmd === 'quick_look' && leg) return XLS;
          if (cmd === 'install_update') return new Promise(() => {});
          return inv(cmd, args);
        } };
    },
  });
  window.__stageEmit = (ev, payload) => (listeners[ev] || []).forEach((cb) => cb({ payload }));
})();
