# Roadmap

Planned work that is not built yet. Each item says why, what to change and what it should save.

## Memory with very large indexes

Seen on a machine with 4.07 million indexed entries (a full scan took 355 s) and a 252 MB
document index. The app process used about 1.1 GB:

| Part | About |
|---|---|
| File index (`index.bin` is 350 MB); the path lookup table alone is about 140 MB | 350 MB, always |
| Document index (`content.idx`) | 250 MB, always |
| List of documents handed to the document reader (`content.list` was 190 MB, over 1.5 million documents) | 250 MB, while documents are read |
| Full scan: the walked tree, one heap string per entry, next to the old index | 400 MB, during a scan |

Measured on Linux with 1 million synthetic files: 98 MB steady, 192 MB at the peak of a first
full scan. Since 0.6.x (PR 15) network shares are no longer read or walked at every start, which
removes most of the document list and the network load on that machine.

1. **Write the document list straight to its file.** `Engine::spawn_content_build` now collects
   every path into a `Vec<Doc>` and then writes `content.list`. Stream it instead.
   Saves about 250 MB at the peak.
2. **Memory-map the document index.** Load `content.idx` as a mapped file instead of reading it
   onto the heap. The file is read-only between builds, so no copy is needed. Saves about
   250 MB of private memory. Check on Windows how Task Manager counts mapped pages.
3. **Smaller path lookup table.** `Index::lookup` is an `FxHashMap<u64, u32>`, which takes 16
   bytes per slot plus control bytes, at about twice as many slots as entries. A
   `hashbrown::HashTable<u32>` keyed on (parent id, name), with the hash computed again from
   the entry, takes 4 bytes per slot. Saves about 100 MB at 4 million entries.
4. **Scan without a string per entry.** `walk::RawEntry` holds a `String` for each name until
   `flatten`. Keep each folder's names in one buffer, or flatten into the new index as folders
   finish. This only affects the peak during a scan, so it comes last; it is also the most work.

Expected after 1 to 3: about 300 MB steady instead of about 650 MB, and no peaks above 1 GB.

Also worth a look: `MAX_DOCS` (250,000) silently drops every document after the first 250,000
in index order. Prefer recently modified documents, or say in Settings that the limit was reached.
