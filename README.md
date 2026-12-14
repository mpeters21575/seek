<p align="center">
  <img src="docs/readme/cover.jpg" alt="Seek, issue 0.6, winter 2026. Cover lines: 2 ms median per keystroke, typed live over 109,000 files. It reads inside your documents: PDF, Office (even 97–2003), code. Nothing leaves your PC: no account, no telemetry. The launcher window shows results for &quot;inv&quot; with a preview of an invoice.">
</p>

<p align="center"><sub>A SPOTLIGHT-STYLE LAUNCHER FOR WINDOWS 10 AND 11 &nbsp;&middot;&nbsp; WRITTEN IN RUST &nbsp;&middot;&nbsp; FREE AND OPEN SOURCE, MIT</sub></p>

<br>

<p><sub><b>IN THIS ISSUE</b></sub></p>

<table>
<tr><td><b>01</b>&nbsp;&nbsp;<a href="#the-search-windows-never-shipped">The&nbsp;story</a></td><td><b>04</b>&nbsp;&nbsp;<a href="#built-to-run-for-weeks">Built&nbsp;to&nbsp;run&nbsp;for&nbsp;weeks</a></td><td><b>07</b>&nbsp;&nbsp;<a href="#getting-it">Getting&nbsp;it</a></td></tr>
<tr><td><b>02</b>&nbsp;&nbsp;<a href="#a-look-around">A&nbsp;look&nbsp;around</a></td><td><b>05</b>&nbsp;&nbsp;<a href="#why-it-is-fast">Why&nbsp;it&nbsp;is&nbsp;fast</a></td><td><b>08</b>&nbsp;&nbsp;<a href="#back-pages">Back&nbsp;pages</a></td></tr>
<tr><td><b>03</b>&nbsp;&nbsp;<a href="#measured-not-estimated">Measured,&nbsp;not&nbsp;estimated</a></td><td><b>06</b>&nbsp;&nbsp;<a href="#the-field-guide">The&nbsp;field&nbsp;guide</a></td><td><b>09</b>&nbsp;&nbsp;<a href="#contributing">Contributing</a></td></tr>
</table>

<p><sub>ALSO &nbsp;<a href="#released-so-far">Released so far</a> &nbsp;&middot;&nbsp; <a href="#whats-next">Roadmap</a></sub></p>

<br>

<sub><b>01</b> &nbsp;/&nbsp; THE STORY</sub>

## The search Windows never shipped

*Press Ctrl + Space anywhere, type three letters, and the file is there. Files, folders, apps and the text inside your documents, in milliseconds.*

<sub>&#9654; The one-minute film, with sound:</sub>

https://github.com/user-attachments/assets/277e7e39-b3d0-49ea-a308-998cb7473c96

On a Mac you press ⌘ Space and your file appears. On Windows the Start-menu search is
slow, mixes in Bing results and can't find half your files. **Seek** is the
Spotlight-style launcher Windows never shipped: one hotkey, instant results, a real
preview, and nothing about you sent anywhere.

Every file, folder and app sits in a compact in-memory index, so results update on every
keystroke in about **2 ms**, and typos are forgiven: `invc` finds *Invoice*. It reads
inside PDF, Word, Excel, PowerPoint, OpenDocument, RTF, Markdown and about 80 code
formats, whole documents and not just their names. That includes the old 97–2003 `.doc`,
`.xls` and `.ppt` files, macro-enabled files and templates. Move to a result and press
**Space**: Quick Look lays out Word, Excel and PowerPoint files with their headings, tables
and pictures, without Office installed.

Files with the same name and size fold into one row with a **3 copies** badge and every
location listed. Every word you type becomes a pill: `finance inv` searches the folder path
too, `.pdf` keeps only PDFs, `-backup` leaves out anything with "backup" in its name or
folder, `docs/rep` searches inside matching folders, and `/^IMG_\d+\.jpg$/` is a regular
expression. Each Git repository is one result, with its branch, remote and commit graph. A file watcher applies changes in about
250 ms, and the header says when the index is being built or brought up to date. Drag the
window's edge to make it as large as you like. Dark, light or follow-system theme, any accent
colour, three densities, your own logo and company name, and every setting explains itself
when you hover its (i).

The installer is about **3 MB**, needs no admin rights, no account and sends no telemetry.
After that Seek **updates itself**: one click, no installer, and only builds signed with the
project's key are accepted. Asking GitHub for the latest release, and downloading one when you
click it, is the only internet traffic Seek has; the automatic check has a switch in Settings.

<p align="center"><sub>&#9670;</sub></p>

<sub><b>02</b> &nbsp;/&nbsp; PORTFOLIO</sub>

## A look around

*Ten rooms of the same small app, as it looks now. All screenshots use the built-in sample data.*

<p align="center">
  <img src="docs/screenshots/quick-look.jpg" alt="Quick Look showing a Word document with its headings, table and bullets">
</p>

<sub><b>QUICK LOOK.</b> Move to a result and press Space. A Word document, laid out by Seek itself: headings, a table, bullets.</sub>

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/screenshots/pills.jpg" alt="Search box with two pills: Contains inv and Exclude backup"><br>
<sub><b>WORDS AS PILLS.</b> Each word is a pill. Switch it from <i>Contains</i> to <i>Exclude</i>, or remove it with ×.</sub>
</td>
<td width="50%" valign="top">
<img src="docs/screenshots/git.jpg" alt="Quick Look of a Git repository: branch, remote, commit count and a commit graph with branches and tags"><br>
<sub><b>REPOSITORIES.</b> One result per Git repository. Space shows its history as a graph.</sub>
</td>
</tr>
</table>

<p align="center">
  <img src="docs/screenshots/status.jpg" alt="Launcher header showing &quot;Indexing... 128,442 items&quot; and an &quot;Update to Seek 0.7.0&quot; button">
</p>

<sub><b>THE HEADER.</b> The indexer says what it is doing, and a new version shows up as one button. The version number is sample data.</sub>

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/screenshots/old-office.jpg" alt="Quick Look showing an Excel 97-2003 spreadsheet, Budget 1998.xls, as a grid with column letters"><br>
<sub><b>FROM THE ARCHIVE.</b> A <code>.xls</code> from 1998, read without Office: every sheet as a grid, percentages as Excel shows them.</sub>
</td>
<td width="50%" valign="top">
<img src="docs/screenshots/actions.jpg" alt="Actions menu with results grouped by type"><br>
<sub><b>ACTIONS.</b> Shift + F10 or right-click; here with results grouped by type.</sub>
</td>
</tr>
</table>

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/screenshots/run.jpg" alt="A question &quot;Run SetupTool.exe? This program is in your Downloads folder.&quot; with Cancel focused and a Run button"><br>
<sub><b>THINK TWICE.</b> A program from the internet, a network share or Downloads asks before it runs. Cancel has the focus, so a second Enter is not a yes.</sub>
</td>
<td width="50%" valign="top">
<img src="docs/screenshots/hidden.jpg" alt="Results for &quot;invoic&quot; with two hidden entries marked by a dashed icon and a Hidden label"><br>
<sub><b>IN PLAIN SIGHT.</b> With hidden files included, they get a dashed icon and a <i>Hidden</i> label.</sub>
</td>
</tr>
</table>

<p align="center">
  <img src="docs/screenshots/light.jpg" alt="Light theme: &quot;invoice&quot; with a duplicate set expanded">
</p>

<sub><b>DAYLIGHT.</b> The light theme, with a duplicate set opened to show every copy.</sub>

<p align="center">
  <img src="docs/screenshots/settings.jpg" alt="Settings: hotkey, behaviour, what to index, look and feel, branding">
</p>

<sub><b>SETTINGS.</b> Hotkey, behaviour, what to index, look and feel, your own branding, and updates, saved the moment you change them. Every option has an (i) that explains it.</sub>

<sub>To see the sample data yourself, open <code>crates/seek-app/ui/index.html</code> in a browser.</sub>

<p align="center"><sub>&#9670;</sub></p>

<sub><b>03</b> &nbsp;/&nbsp; THE NUMBERS</sub>

## Measured, not estimated

Every number below comes from `crates/seek-core/examples/bench.rs`
or `soak.rs`, and says which machine it ran on. **None of it was measured on Windows yet.**
Run it on your own folders:

```
cargo run --release -p seek-core --example bench -- C:\Users\you
cargo run --release -p seek-core --example soak  -- C:\Users\you
```

#### At a glance

| | |
|---|---|
| Per keystroke, 1.14 million entries (Apple M5, 10 cores) | **0.4 – 6.5 ms** |
| Per keystroke, 110k entries (4-core Linux container) | **0.1 – 2.2 ms** |
| 20,000 queries typed letter by letter while files change, 109k files + 50k documents' text | **1.7 ms median, 3.6 ms p99**, worst 20 ms |
| Memory over that whole soak (search process; document text read in a separate worker) | **147 – 179 MB**, flat |
| Index in RAM | **87 – 97 bytes per entry** (1.1M entries: 107 MB incl. lookup map) |
| Load the saved index | **6 ms** for 110k entries, **60 ms** for 1.1M (4-core container); 13 ms for 1M on the M5 |
| *Re-index now* when nothing changed (110k entries) | **10 ms** instead of a 43 ms full walk |

#### Typing, 1.1 million entries, 4 cores

The `/usr` tree of a Linux container indexed 10 times over (1,100,720 entries), so the
match counts are large. "fresh" scans every entry, "refine" only re-checks what the
previous keystroke matched.

| Keystroke | Kind | Time | Matches |
|---|---|---:|---:|
| `i` | fresh | 16.6 ms | 626,030 |
| `in` | refine | 15.0 ms | 312,460 |
| `inv` | refine | 4.9 ms | 64,780 |
| `invo` | refine | 1.7 ms | 9,240 |
| `invoice` | refine | 1.2 ms | 2,440 |
| `r` → `report` | fresh, then refine | 12.6 → 2.1 ms | 469,180 → 4,830 |
| `m` → `main` | fresh, then refine | 10.2 → 3.6 ms | 376,050 → 44,670 |
| `r` → `readme` | fresh, then refine | 12.5 → 1.1 ms | 469,180 → 2,770 |

#### Worst case: every query from scratch

No refinement, 20 runs each, 4-core Linux container.

| Query | 110k entries, median | 1.1M entries, median / p95 |
|---|---:|---:|
| `e` | 2.0 ms | 16.5 / 17.3 ms |
| `in` | 1.9 ms | 16.2 / 17.0 ms |
| `inv` | 0.9 ms | 5.9 / 6.5 ms |
| `invoice` | 0.4 ms | 2.4 / 2.4 ms |
| `finance inv` | 0.7 ms | 3.7 / 3.8 ms |
| `docs/rep` | 1.4 ms | 8.7 / 9.1 ms |
| `xyzzyq` (no match) | 0.2 ms | 1.2 / 1.3 ms |

One-letter queries over a million entries are the slowest case (~16 ms on 4 cores); the
UI only shows the top 100, and the next keystroke cancels the search still running.
More cores scale this down: the M5 does the same work in at most 6.5 ms.

#### Soak: weeks of use, compressed

`soak.rs` indexes 109k files with the text of 50k documents, then types 20,000 queries
letter by letter while creating, renaming and deleting files the whole time.

| | |
|---|---|
| Search latency | 1.67 ms median, 3.6 ms p99, 20.5 ms worst |
| Resident memory | 147 MB at start, 179 MB at most, no upward trend |
| Engine data (name index + document index) | 62 MB |
| Before the fixes in 0.5.0 | 860 MB at start growing to 2.2 GB; worst query 230 ms |

<p align="center"><sub>&#9670;</sub></p>

<sub><b>04</b> &nbsp;/&nbsp; ENGINEERING</sub>

## Built to run for weeks

*Seek sits in the tray all day, so stability got the same attention as speed.*

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/quote-hostile-dark.svg">
    <img src="docs/readme/quote-hostile-light.svg" width="760" alt="A 1 MB PDF that inflates to 200 MB is a test case, not a crash.">
  </picture>
</p>

- **Hostile files can't take it down.** PDFs are pre-scanned for absurd nesting and
  decompression bombs before the parser sees them (both would abort the process, which
  no `catch_unwind` can stop). Office files have per-document text, image and nesting
  budgets. Regression tests feed it a 1 MB PDF that inflates to 200 MB, 100,000 nested
  brackets, 2 million `&` characters and a 2 KB spreadsheet that used to expand to 2 GB.
- **No disk access while holding a lock.** A disconnected network drive can block a
  file check for seconds; those checks run off the search path.
- **Document reading in its own process.** Text is pulled out of PDFs and Office files
  by a separate `seek.exe --content-worker` process at below-normal priority. It writes a
  compact `content.idx` and exits, so its peak memory is returned to Windows the moment
  it is done and a parser crash can't take the launcher with it.
- **Bounded memory.** Caches are capped, the document index is built from interned word
  ids (4 bytes per word instead of a heap string), and the app uses mimalloc, which
  returns memory to Windows after rebuilds. A soak test of 20,000 searches with constant
  file churn shows no growth.
- **Self-healing.** If the indexer thread ever panics it restarts with a fresh scan
  instead of silently stopping live updates. The index is saved on log-off and during
  upgrades, not only on Quit.
- **Least privilege.** The web view can read exactly one file from disk: the one open in
  Quick Look. Destructive actions accept only full item paths, never a drive root or a
  wildcard, and deleting on a drive without a Recycle Bin asks first.

<p align="center"><sub>&#9670;</sub></p>

<sub><b>05</b> &nbsp;/&nbsp; UNDER THE HOOD</sub>

## Why it is fast

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/quote-bitmask-dark.svg">
    <img src="docs/readme/quote-bitmask-light.svg" width="760" alt="One AND instruction rejects any name that lacks a letter of the query.">
  </picture>
</p>

Search is a scan over a compact in-memory index. Each step is cheaper than the next,
so most entries are rejected almost for free.

1. **Compact index layout.** Each entry is 24 bytes of metadata plus an 8-byte
   *character mask* plus its name, in three contiguous arrays. Paths are never stored:
   each entry keeps its parent's id, and the ~100 visible paths are rebuilt on demand.
   One million files take about 60 MB plus a lookup map.
2. **Bitmask prefilter.** The mask records which of a–z, 0–9, `.`, `_` and `-` occur in a
   name. One `AND` rejects any name that lacks a letter of the query, before any string
   comparison.
3. **Parallel and cancellable.** The index is split into 16k-entry chunks across all cores
   with [nucleo](https://github.com/helix-editor/nucleo), the fuzzy matcher from the Helix
   editor. Every keystroke cancels the search still running for the previous one, so
   results never queue up behind stale queries.
4. **Incremental refinement.** Going from `inv` to `invo` only re-checks what `inv`
   matched, which is a strict superset.
5. **Instant start.** The index is saved as raw arrays. On launch it loads in about 15 ms
   for 1M entries, then a fresh scan runs in the background and is swapped in atomically.
6. **Fast scanning on Windows.** `FindFirstFileExW` with `FindExInfoBasic` and
   `FIND_FIRST_EX_LARGE_FETCH` returns names, attributes and modified dates in bulk,
   without a `stat` per file. Every folder is listed on its own worker thread.
7. **Quick re-index.** Adding, removing or renaming an entry changes its folder's modified
   time on NTFS and ReFS. *Re-index now* reads each folder's own time (`GetFileAttributesExW`,
   no handle, no listing) and lists only folders whose time changed; the rest is copied from
   the index. No hashing: that would read every byte of every file. Not seen this way: a file
   whose contents changed while Seek wasn't running keeps its old size and date until the next
   full scan (at every start-up, or *Full rebuild*). FAT/exFAT drives always get a full walk.
8. **Live updates.** The `ReadDirectoryChangesW` watcher (via `notify`) applies creates,
   deletes and renames within about 250 ms. It re-checks each path against the disk, so
   missed or duplicated events can't corrupt the index.
9. **The UI stays out of the way.** The window stays alive while hidden, so summoning it is
   just a show and focus. Results are capped at 100 rows. Previews load once arrow-key
   repeats settle (45 ms) and are cached.

Numbers for all of this are in [Measured, not estimated](#measured-not-estimated).

### Accuracy and ranking

- **Fuzzy matching** (`invc` finds `Invoice`), with bonuses for word starts, prefixes and
  exact names. Switch to plain substring matching in Settings.
- **Multi-word queries.** `finance inv` matches `inv` in the name and `finance` in any
  parent folder.
- **Extension filter.** A word starting with a dot filters on the extension: `invoice .pdf`
  shows only PDFs, `.doc` also finds `.docx`, `report .pdf .xlsx` finds either, and `.pdf`
  alone lists every PDF. On its own a dot-word still finds dotfiles (`.git`, `.gitignore`).
- **Duplicates.** Files with the same name (ignoring case) and the same size show as one
  result with a "3 copies" badge; the count line says how many duplicate sets there are.
  The selected result lists every location under it and in the preview pane;
  double-click a location to open that copy (Ctrl+double-click shows it in its folder).
  Copies are found among the best ~300 name matches, not across the whole disk, and
  size + name is a heuristic: files are not hashed. Empty files are never treated as copies.
- **Path queries.** `docs/rep` finds names matching `rep` inside folders whose path
  contains `docs`.
- **Ranking.**
  - *Rank by recent use*: frecency with a 14-day half-life, so things you open often rise.
  - Recently modified files get a small boost.
  - Deeply nested and hidden files rank lower.
  - Apps get a boost.
- **Apps.**
  - Start-menu shortcuts (all users and the current user) are found instantly.
  - Microsoft Store apps come from `Get-StartApps` in the background and launch through
    `shell:AppsFolder`.
- **Search inside documents.**
  - An inverted word index over PDF, Word, Excel and PowerPoint (also 97–2003 and macro/template files), OpenDocument, RTF, Markdown, text and about
    80 code formats.
  - camelCase is split: `InvoiceService` matches "service".
  - Extraction results are cached by modified time, so only changed files are re-read.
  - Documents on network shares and online-only files (OneDrive, SharePoint) are never read:
    their names are searchable, their contents are not, and nothing is downloaded.
  - Documents are read in a separate low-priority process that streams the words to disk
    while it reads, so its memory stays close to the size of the finished index.
  - Whole documents are indexed (up to 60,000 distinct words each, enough for a book).
  - Malformed PDFs are skipped.

### How it's built

```
crates/seek-core   the engine, 100% Rust: index, matcher, walker, watcher,
                   document index, PDF/Office readers, previews (50 tests)
crates/seek-app    Tauri 2 shell: windows, global hotkey, tray, installer hooks;
                   ui/ is plain HTML/CSS/JS, no framework, no build step
```

All indexing, matching and file parsing is Rust. The window is a WebView2 page
(preinstalled on Windows 11) that renders at most 100 rows.

<p align="center"><sub>&#9670;</sub></p>

<sub><b>06</b> &nbsp;/&nbsp; REFERENCE</sub>

## The field guide

*Every key, and what the preview shows.*

| Key | Action |
|---|---|
| ↑ / ↓, PgUp / PgDn | Move through results. The right pane previews the selection. |
| ↵ | Open. A program that was downloaded or sits on a network share asks first (*Run?*); programs installed on this PC start right away. |
| Shift + ↵ | Open with… (choose the app) |
| Ctrl + ↵ | Reveal in Explorer |
| Alt + C | Copy path |
| F2 | Rename |
| Del | Move to the Recycle Bin (after moving with ↑/↓; while typing, Del edits the text). Asks first. |
| Shift + F10, Menu key, right-click | All actions for the selected result |
| Space | **Quick Look**: opens the selected result full-size, after moving to it with ↑/↓ or a click. While you type in the search box, Space is just a space, so `finance inv` types normally. In Quick Look ↑/↓ moves to the next file, PgUp/PgDn scrolls, Space or Esc closes, and typing a letter goes back to the search. |
| Drag the panel's edge | Resize the launcher; it keeps that size. Double-click the edge for the default size. |
| Ctrl + G | Group results: None · Folder · Type · Size (also the switch at the right of the scope row) |
| Tab / Shift + Tab | Next / previous scope (All · Files · Folders · Apps · Recent) |
| Esc | Clear the query; press again to hide |
| Ctrl + , | Settings |

Results have file-type icons ([Phosphor](https://phosphoricons.com), MIT): PDF, Word,
Excel, PowerPoint, images, video, audio, archives and the common code formats each get their
own icon and a muted colour. They are one inline SVG sprite, so a row's icon is a single
cloned `<use>` element: no image loading, nothing extra per keystroke.

The preview pane shows the full path of the selection under its details, and images, the first lines of text and code files, the text of
PDF (first pages, so large PDFs show quickly), Word, Excel and PowerPoint files (also the
97–2003 `.doc`, `.xls` and `.ppt`, and macro-enabled files and templates), and a folder's
contents. A ZIP file (also `.jar`, `.nupkg`, `.epub` and other ZIP-based files) shows what is
inside, like a folder; nothing is unpacked, and only the list at the end of the file is read.

For files Seek can't read itself (HEIC, RAW, PSD, TIFF, video, and whatever else has a
thumbnail in Explorer), the pane shows **the thumbnail Windows makes**. Windows gets it from
thumbnail handlers installed with other programs, so Seek asks for it in a short-lived helper
process: a handler that crashes or hangs on a damaged file ends the helper, not Seek. Online-only
OneDrive files are not asked for, since that would download them. Anything else gets a badge
with its type.

Quick Look shows the whole file:
- Text and code files up to 1 MB.
- PDF pages, using the web view's built-in PDF viewer.
- Images, video and audio, played by the web view.
- **Word, Excel and PowerPoint laid out**: headings, bold/italic/underline, bullet lists,
  tables and pictures; every sheet as a grid with column letters (dates and percentages as
  Excel shows them); every slide as a card.
  Seek reads the files itself, so Office doesn't need to be installed.
- Macro-enabled, template and slideshow files (`.docm`, `.dotx`, `.xlsm`, `.xltx`, `.pptm`,
  `.ppsx`, `.potx`…) are laid out the same way.
- The text of OpenDocument (`.odt`, `.ods`, `.odp`) and RTF files.
- The 97–2003 formats (`.doc`, `.xls`, `.ppt`): their text, tables, sheets and slides,
  without formatting or pictures.
- A folder's contents with sizes, and the top level of a ZIP file the same way.

The web view may only load the file you are looking at, nothing else on disk.

Grouping by size puts the largest files first; folder and type groups are ordered by their best match.

<p align="center"><sub>&#9670;</sub></p>

<sub><b>07</b> &nbsp;/&nbsp; SERVICE</sub>

## Getting it

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/quote-local-dark.svg">
    <img src="docs/readme/quote-local-light.svg" width="760" alt="No account, no telemetry, no admin rights. Nothing leaves your PC.">
  </picture>
</p>

#### Installer (recommended)

Download `Seek_0.8.0_x64-setup.exe` (from the GitHub release, or `dist/` after a build) and run it.

- It installs for your user only, with no admin rights, to `%LOCALAPPDATA%\Seek`.
- **Upgrading:** run the new installer over an existing Seek. It closes Seek, replaces the
  program in place and starts it again, without asking anything: no uninstall step, settings,
  history, index, shortcuts and the start-up choice are kept. Installing an *older* version
  over a newer one still shows the full installer (so nothing is downgraded by accident).
- It adds a Start-menu entry and starts Seek at login, hidden in the tray, so
  **Ctrl + Space** works right away. Turn this off with **Start with Windows** in
  Settings (or in *Task Manager → Startup apps*; Settings shows either change).
  Updating Seek keeps your choice.
- WebView2 is part of Windows 11. On older systems the installer downloads it silently.
- Uninstall from *Settings → Apps*. Tick *Delete the application data* to also remove
  settings, history and the index caches.

Until releases are code-signed, Windows shows *Unknown publisher* and SmartScreen warns on
first run: choose *More info → Run anyway*. Signing is applied for with SignPath Foundation;
see the code signing policy below.

#### Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org). Signed files show *SignPath Foundation* as the
publisher.

- Authors and committers: [mpeters21575](https://github.com/mpeters21575)
- Reviewers: every pull request from outside the team is reviewed by a committer before it is merged.
- Approvers: [mpeters21575](https://github.com/mpeters21575) approves every signing request.

Only `Seek.exe` and the installer built by GitHub Actions from this repository's tags are
signed (`.github/workflows/release.yml`, setup in [docs/signing.md](docs/signing.md)).

**Privacy.** Seek sends nothing about you, your files or your searches. Its only network
traffic is asking GitHub for the latest release and downloading an update when you click it;
GitHub sees your IP address, as with any visit. The automatic check is switched off with
*Check automatically* in Settings, or for a whole PC with `policy.toml`.

#### Updates

Seek updates itself, without running an installer. About 30 seconds after start, every 6 hours,
and when you open the launcher more than an hour after the last check, it asks GitHub (in the
background) for the latest release. When that is newer, the launcher shows
**Update to Seek x.y.z** next to the logo, and the tray menu gets the same entry. Click it and Seek:

1. downloads `Seek.exe` from the release into its own folder, as `Seek.exe.new`,
2. checks its signature (below), the size and SHA-256 that GitHub publishes, and that it is a
   Windows program,
3. renames the running `Seek.exe` to `Seek.exe.old` and puts the new one in its place (if
   anything fails, the old one is put back and the notice says why),
4. starts the new version and quits; the new version waits for the old one to close, opens the
   launcher with *Updated to Seek x.y.z* and deletes `Seek.exe.old`.

Settings, history and the index are untouched, and for an installed Seek the version in
*Settings → Apps* is updated too. It works for the portable copy as well, as long as its folder
is writable. *Settings → Updates & about* shows the version you have, when Seek last checked
and whether a newer one is out, with **Check now** and **Update now**. Turn the automatic checks
off with **Check automatically**; Seek then only contacts GitHub when you press *Check now*.

**Signed updates.** Every release carries `Seek.exe.minisig`, a
[minisign](https://jedisct1.github.io/minisign/) (Ed25519) signature made in the release
workflow with a key only the maintainer holds. The public half is built into Seek. Seek
installs an update only when that signature is valid for exactly that file *and* that version,
so a tampered download, a fake release or an older signed build passed off as newer is refused,
even if GitHub, HTTPS or a company proxy were compromised. A release without a signature or
checksum is not offered at all. The very first signed version still has to be installed by an
older Seek that only checks the checksum, or by hand.

**Turning updates off for good** (for machines where IT manages software): add
`disable_updates = true` to `settings.toml` while Seek is closed. Seek then never checks or
installs, and the Settings window hides the switch and can't turn it back on.

#### Portable

Unzip `Seek-windows-x64.zip` anywhere, keep `Seek.exe` and `WebView2Loader.dll` together,
and run `Seek.exe`. For auto-start, put a shortcut with the argument `--hidden` in
`shell:startup`.

#### Build the installer from macOS

```bash
brew install rustup mingw-w64 nsis
rustup target add x86_64-pc-windows-gnu
cargo install tauri-cli --version "^2"
./scripts/build-windows.sh      # → dist/Seek_0.8.0_x64-setup.exe + dist/Seek-windows-x64.zip
```

The script sets a UTF-8 locale: Homebrew's `makensis` crashes (`std::bad_alloc`) without one.

#### Build on Windows (MSVC)

```powershell
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"
cargo install tauri-cli --version "^2"
cd crates\seek-app
cargo tauri build          # → target\release\bundle\nsis\Seek_0.8.0_x64-setup.exe
```

The MSVC build links the WebView2 loader statically, so it needs no DLL.

For development: `cargo run -p seek`. To check the code: `cargo test --workspace`. For the
benchmark: `cargo run --release -p seek-core --example bench -- C:\Users\you`.

<p align="center"><sub>&#9670;</sub></p>

<sub><b>08</b> &nbsp;/&nbsp; BACK PAGES</sub>

## Back pages

### Released so far

| Feature | Version |
|---|---|
| Git repositories as one result, with a commit graph | 0.8.0 |
| Words as pills, with *Exclude* (`-word`) | 0.8.0 |
| Regular expressions (`/…/`) | 0.8.0 |
| Documents preview as a page | 0.8.0 |
| Icons follow the accent colour | 0.8.0 |
| New installs index the whole system drive | 0.8.0 |
| *Updates & about* in Settings | 0.7.0 |
| Ask before running downloads | 0.7.0 |
| Secrets stay out of document search | 0.7.0 |
| ZIP contents and Explorer thumbnails in the preview | 0.7.0 |
| Hidden files marked | 0.7.0 |
| `policy.toml` for administrators | 0.7.0 |
| Signed updates | 0.6.1 |
| Resizable launcher | 0.6.1 |
| An explanation (i) for every setting | 0.6.1 |
| Updates itself | 0.6.0 |
| Office 97–2003 files (`.doc`, `.xls`, `.ppt`) | 0.6.0 |
| Indexer status in the header | 0.6.0 |
| Extension filter (`invoice .pdf`) | 0.5.1 |
| Duplicates folded into one result | 0.5.1 |
| Quick Look for Word, Excel and PowerPoint | 0.5.1 |
| Own logo, accent colour and company name | 0.5.1 |

Full notes per version: [docs/releases](docs/releases).

### Where things live

| | |
|---|---|
| Settings (saved instantly) | `%APPDATA%\Seek\settings.toml` |
| Open history | `%APPDATA%\Seek\history.json` |
| Logo (a copy) | `%APPDATA%\Seek\custom-icon-….png` / `.ico` |
| Policy (optional, written by an administrator) | `%ProgramData%\Seek\policy.toml` |
| Index caches | `%LOCALAPPDATA%\SeekIndex\index.bin`, `content.bin`, `content-<number>.idx` (or the folder set in *Store index in*) |
| Update in progress | `Seek.exe.new` / `Seek.exe.old` next to `Seek.exe` (removed after the update) |
| Log (each run, max 4 MB) | `%LOCALAPPDATA%\SeekIndex\seek.log` |

Settings mirrors the design:
- **Hotkey:** recorder, presets, and **double-tap Ctrl** through a low-level keyboard hook.
- **Behaviour:** fuzzy matching, rank by recent use, preview pane, clear on close, ask before
  running downloads, start with Windows.
- **Updates & about:** the installed version, update status with *Check now* / *Update now*,
  automatic checks on or off, and who made Seek.
- **Index:** folders to index, skip list (type an entry and press ↵, × removes one),
  **Store index in** (any folder; the index files are moved there, nothing is re-read),
  hidden files, other drives, document contents, **Re-index now** (quick) and **Full rebuild**.
- **Look:** theme dark / light / system, five accent colours or any colour (the ··· swatch;
  it keeps your colour until *Reset*), three densities.
- **Branding:** a logo (PNG or ICO) and company name, shown at the top of the launcher. The
  logo is also the tray and window icon.

Skip-list entries:
- `node_modules` skips any file or folder with that name.
- `bin/obj` skips either name.
- `~/AppData/Local/Temp` skips that one folder.
- `*.tmp` is a wildcard on names.

A new install also skips `.ssh`, `.aws`, `id_rsa*`, `*.pem`, `*.pfx` and `*.kdbx`, so key
stores don't show up in results. An existing skip list is left as it is.

**Never read for search, whatever the settings:** `.env` files, files with `password`,
`passwd`, `wachtwoord`, `secret` or `credential` in their name, and everything under `.ssh`,
`.aws`, `.gnupg`, `.azure`, `.kube` and `.docker`. They are still found by name and still
preview, but their words don't go into the document index, where a password would stay
readable after the file is gone.

#### Policy: settings fixed for every user

For a roll-out to many PCs, an administrator can put `policy.toml` in `%ProgramData%\Seek`.
A file an administrator wrote there can't be changed or removed by a normal user. Roll it out
to every PC, even an empty one: where none exists, any user of that PC could create it. Every key is optional; what is named is fixed
and shows as *Set by your administrator* in Settings, the rest stays the user's choice.

```toml
disable_updates = true       # IT rolls out new versions
check_updates = false
confirm_run = true           # always ask before running a downloaded program
[index]
contents = false             # never read inside documents
hidden = false
external = false             # never index other drives and shares
skip = ["Finance", "*.pst"]  # always left out, on top of the user's own list
```

Seek reads it at start. A file it can't read as a policy is reported in the log and ignored.

### Known limits

- **Old Office formats** (`.doc`, `.xls`, `.ppt`, Office 97–2003) are shown and searched as
  text and tables only, without formatting or pictures.
- **Reading the NTFS Master File Table** (how *Everything* indexes a drive in about a second)
  needs administrator rights, so Seek uses the directory walker. An elevated helper service
  was decided against: see [ROADMAP.md](ROADMAP.md).
- **Other drives and network drives** are indexed only when *External and network drives* is on
  (off by default; Settings lists the drives it adds).
- **Network shares** (mapped drives, `\\server\share` folders) are indexed by name only and
  listed again about once a week, at a random hour per computer, so a file server shared by
  many people is not walked by all of them at every login. Seek does not watch them for
  changes, and a share that goes offline (VPN off) keeps its results until it is back.
  *Full rebuild* in Settings lists them again right away.
- **Case-only renames made in Explorer** (`report.pdf` → `Report.pdf`) keep the old
  spelling in results until the next rescan; renames made in Seek (F2) show at once.
- **File names that aren't valid Unicode** (rare, unpaired UTF-16 surrogates) are stored
  approximately, so live updates can miss them until the next full scan.
- **Duplicates** are matched by name and size, not by content.
- **Very large indexes** (millions of entries) use a few hundred MB. Above 250,000 documents
  Seek reads the most recently changed ones and finds the rest by name; Settings says how many.
- **Shell thumbnails** show in the preview pane only, not in Quick Look, and only for file
  types that have a thumbnail in Explorer on that PC.
- **7z, RAR and ISO** files show no contents; only ZIP-based files do.

### What's next

Planned work that is not built yet, with what it should save, is in [ROADMAP.md](ROADMAP.md).
First up: a scan that needs less memory at its peak.

### Security: accepted risks

Two known points, deliberately left as they are:

- **The index holds document text unencrypted.** `content.bin` in `%LOCALAPPDATA%\SeekIndex`
  contains the extracted text of every indexed document, readable by your Windows account like
  the documents themselves. Encrypting it with a key that same account can use would not stop
  malware running as you, and disk encryption (BitLocker) already covers a stolen laptop. What is
  left: text of deleted files stays until the next rescan, and text from network or removable
  drives ends up on the local disk. Keep confidential folders out of the index (skip list, or
  *Document contents* off) if that matters.
- **The program folder is writable by you, and Seek starts via `HKCU\…\Run`.** That is how
  every per-user install works (`%LOCALAPPDATA%\Seek`, no admin rights needed, which is also what
  lets Seek update itself). Malware running as you could replace `Seek.exe`, but it could just as
  well add its own Run entry; this is not a boundary Seek can defend. Updates from the internet
  are protected by the signature check above.

<p align="center"><sub>&#9670;</sub></p>

<sub><b>09</b> &nbsp;/&nbsp; LETTERS</sub>

## Contributing

Seek is open source and contributions are welcome: bug reports, fixes, new file formats,
translations. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. In short:

- Open an issue before a large change, so the idea can be agreed before you build it.
- Every change comes in through a pull request. CI runs `cargo fmt --check`, clippy with
  warnings as errors and all tests on Windows and Linux.
- The maintainer reviews and merges every pull request; nothing lands without that review.
- Report security problems privately, as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE). Bundled fonts and icons keep their own licenses, listed in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
