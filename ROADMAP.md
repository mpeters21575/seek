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

Done after 0.6.2: the document list is bounded (at most 250,000 documents, the most recently
changed first, chosen from 12 bytes per candidate instead of a path each), `content.idx` is
mapped instead of read onto the heap, and the path lookup table holds ids only (4 bytes a slot
instead of 16). Not yet measured on that machine.

Left:

1. **Scan without a string per entry.** `walk::RawEntry` holds a `String` for each name until
   `flatten`. Keep each folder's names in one buffer, or flatten into the new index as folders
   finish. This only affects the peak during a scan, so it comes last; it is also the most work.

2. **Check on Windows how Task Manager counts the mapped document index.** The pages belong
   to the file cache and can be dropped, but they may still show in the working set.

## Not planned

**Reading the NTFS change journal (USN) instead of walking the disk at start.** It would cut a
355 s first scan to seconds, but needs administrator rights or a service running as SYSTEM on
every PC. Decided against (December 2026): for a roll-out to hundreds of PCs that service is a
larger risk than the scan time it saves.
