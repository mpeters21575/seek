<div align="center">

# Seek

### The missing search engine in Windows — written in Rust

Press **Ctrl + Space** anywhere, type three letters, and the file is there.<br>
Files, folders, apps and the text inside your documents, in milliseconds.

![Rust](https://img.shields.io/badge/engine-100%25%20Rust-b7410e?logo=rust&logoColor=white)
![Windows 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4?logo=windows&logoColor=white)
![Installer](https://img.shields.io/badge/installer-~3%20MB-2ea043)
![Offline](https://img.shields.io/badge/data-never%20leaves%20your%20PC-555)

![Seek: results for "inv", duplicates folded into one row, preview pane on the right](docs/screenshots/search.jpg)

</div>

On a Mac you press ⌘ Space and your file appears. On Windows the Start-menu search is
slow, mixes in Bing results and can't find half your files. **Seek** is the
Spotlight-style launcher Windows never shipped: one hotkey, instant results, a real
preview, and nothing sent anywhere.

## Highlights

| | |
|---|---|
| ⚡ **Instant** | Every file, folder and app is held in a compact in-memory index. Results update on every keystroke in about **2 ms**, typos forgiven (`invc` finds *Invoice*). |
| 📄 **Searches inside documents** | PDF, Word, PowerPoint, Excel, ODT, Markdown and ~80 code formats: whole documents, not just names. |
| 👁 **Quick Look** | Press **Space** on any result: PDFs, images, video, audio, code, and **Word, Excel and PowerPoint laid out** with headings, tables and pictures. Office does not need to be installed. |
| 🧩 **Duplicates spotted** | Files with the same name and size fold into one row with a **"3 copies"** badge and every location listed. |
| 🔎 **Precise when you need it** | `finance inv` searches the folder path too, `invoice .pdf` keeps only PDFs, `docs/rep` searches inside matching folders. |
| 🔄 **Always current** | A file watcher applies changes in ~250 ms. *Re-index now* re-reads only folders that changed. |
| 🎨 **Yours** | Dark, light or system theme, any accent colour, three densities, your own logo and company name in the header and tray. |
| 🔒 **Small and local** | ~3 MB installer, no admin rights, no account, no telemetry. Upgrades install in place. |

| Quick Look (Space) | Actions (Shift + F10, right-click) |
|---|---|
| ![Quick Look showing a Word document with its headings, table and bullets](docs/screenshots/quick-look.jpg) | ![Actions menu with results grouped by type](docs/screenshots/actions.jpg) |

![Settings: hotkey, behaviour, what to index, look and feel, branding](docs/screenshots/settings.jpg)

*Screenshots use the built-in sample data: open `crates/seek-app/ui/index.html` in a browser.*

## By the numbers

Measured, not estimated (`crates/seek-core/examples/bench.rs` and `soak.rs`):

| | |
|---|---|
| Per keystroke, 1.14 million entries (Apple M5 dev machine) | **0.4 – 6.5 ms** |
| Per keystroke, 109k files + 50k documents' text, 20,000 queries typed letter by letter while files change (Linux CI container) | **1.7 ms median, 3.5 ms p99** |
| Memory for that index + document index | **~62 MB** of data; process stays flat at ~180–215 MB over the whole soak |
| Start-up: load the saved index (1M entries) | **13 ms** |
| *Re-index now* when little changed (101k entries) | **8 ms** instead of a 34 ms full walk |

Not yet measured on a Windows machine; the table says where each number comes from.

## Built to run for weeks

Seek sits in the tray all day, so stability got the same attention as speed:

- **Hostile files can't take it down.** PDFs are pre-scanned for absurd nesting and
  decompression bombs before the parser sees them (both would abort the process, which
  no `catch_unwind` can stop). Office files have per-document text, image and nesting
  budgets. Regression tests feed it a 1 MB PDF that inflates to 200 MB, 100,000 nested
  brackets, 2 million `&` characters and a 2 KB spreadsheet that used to expand to 2 GB.
- **No disk access while holding a lock.** A disconnected network drive can block a
  file check for seconds; those checks run off the search path.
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

## How it's built

```
crates/seek-core   the engine, 100% Rust: index, matcher, walker, watcher,
                   document index, PDF/Office readers, previews (48 tests)
crates/seek-app    Tauri 2 shell: windows, global hotkey, tray, installer hooks;
                   ui/ is plain HTML/CSS/JS, no framework, no build step
```

All indexing, matching and file parsing is Rust. The window is a WebView2 page
(preinstalled on Windows 11) that renders at most 100 rows.

## Keys

| Key | Action |
|---|---|
| ↑ / ↓, PgUp / PgDn | Move through results. The right pane previews the selection. |
| ↵ | Open |
| Shift + ↵ | Open with… (choose the app) |
| Ctrl + ↵ | Reveal in Explorer |
| Alt + C | Copy path |
| F2 | Rename |
| Del | Move to the Recycle Bin (after moving with ↑/↓; while typing, Del edits the text). Asks first. |
| Shift + F10, Menu key, right-click | All actions for the selected result |
| Space | **Quick Look**: opens the selected result full-size, the first one included, no arrow keys needed. ↑/↓ moves to the next file, PgUp/PgDn scrolls, Space or Esc closes. Typing a letter goes back to the search; if Quick Look was opened while typing, the space is kept, so `finance inv` still types normally. Shift + Space always types a space. |
| Ctrl + G | Group results: None · Folder · Type · Size (also the switch at the right of the scope row) |
| Tab / Shift + Tab | Next / previous scope (All · Files · Folders · Apps · Recent) |
| Esc | Clear the query; press again to hide |
| Ctrl + , | Settings |

Results have file-type icons ([Phosphor](https://phosphoricons.com), MIT): PDF, Word,
Excel, PowerPoint, images, video, audio, archives and the common code formats each get their
own icon and a muted colour. They are one inline SVG sprite, so a row's icon is a single
cloned `<use>` element: no image loading, nothing extra per keystroke.

The preview pane shows the full path of the selection under its details, and images, the first lines of text and code files, the text of
PDF (first pages, so large PDFs show quickly), DOCX, PPTX and XLSX files, and a folder's
contents. Anything else gets a badge with its type.

Quick Look shows the whole file:
- Text and code files up to 1 MB.
- PDF pages, using the web view's built-in PDF viewer.
- Images, video and audio, played by the web view.
- **Word, Excel and PowerPoint laid out**: headings, bold/italic/underline, bullet lists,
  tables and pictures; every sheet as a grid with column letters; every slide as a card.
  Seek reads the files itself, so Office doesn't need to be installed.
- The text of ODT files.
- A folder's contents with sizes.

The web view may only load the file you are looking at, nothing else on disk.

Grouping by size puts the largest files first; folder and type groups are ordered by their best match.

## Install on Windows

### Installer (recommended)

Download `Seek_0.5.0_x64-setup.exe` (from the GitHub release, or `dist/` after a build) and run it.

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

The installer is unsigned, so Windows shows *Unknown publisher* and SmartScreen warns on
first run: choose *More info → Run anyway*. Only a code-signing certificate removes this.

### Portable

Unzip `Seek-windows-x64.zip` anywhere, keep `Seek.exe` and `WebView2Loader.dll` together,
and run `Seek.exe`. For auto-start, put a shortcut with the argument `--hidden` in
`shell:startup`.

### Build the installer from macOS

```bash
brew install rustup mingw-w64 nsis
rustup target add x86_64-pc-windows-gnu
cargo install tauri-cli --version "^2"
./scripts/build-windows.sh      # → dist/Seek_0.5.0_x64-setup.exe + dist/Seek-windows-x64.zip
```

The script sets a UTF-8 locale: Homebrew's `makensis` crashes (`std::bad_alloc`) without one.

### Build on Windows (MSVC)

```powershell
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"
cargo install tauri-cli --version "^2"
cd crates\seek-app
cargo tauri build          # → target\release\bundle\nsis\Seek_0.5.0_x64-setup.exe
```

The MSVC build links the WebView2 loader statically, so it needs no DLL.

For development: `cargo run -p seek`. To check the code: `cargo test --workspace`. For the
benchmark: `cargo run --release -p seek-core --example bench -- C:\Users\you`.

## Why it is fast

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

Measured on the development Mac (Apple M5, 10 cores) over a real home folder of **1.14 million**
entries (`examples/bench.rs`; `examples/soak.rs` checks memory and latency over time):

| | |
|---|---|
| Per keystroke while typing (`i`→`invoice`, `r`→`readme`…) | 0.4 – 6.5 ms |
| Worst case, any query from scratch | ≤ 12 ms |
| Load the index cache | 13 ms |
| Full rescan (warm OS cache, in the app) | 5.2 s |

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
  - An inverted word index over PDF, DOCX, PPTX, XLSX, ODT, Markdown, text and about
    80 code formats.
  - camelCase is split: `InvoiceService` matches "service".
  - Extraction results are cached by modified time, so only changed files are re-read.
  - Whole documents are indexed (up to 60,000 distinct words each, enough for a book).
  - Malformed PDFs are skipped.

## Where things live

| | |
|---|---|
| Settings (saved instantly) | `%APPDATA%\Seek\settings.toml` |
| Open history | `%APPDATA%\Seek\history.json` |
| Logo (a copy) | `%APPDATA%\Seek\custom-icon-….png` / `.ico` |
| Index caches | `%LOCALAPPDATA%\SeekIndex\index.bin`, `content.bin` (or the folder set in *Store index in*) |
| Log (each run, max 4 MB) | `%LOCALAPPDATA%\SeekIndex\seek.log` |

Settings mirrors the design:
- **Hotkey:** recorder, presets, and **double-tap Ctrl** through a low-level keyboard hook.
- **Behaviour:** fuzzy matching, rank by recent use, preview pane, clear on close, start with Windows.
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

## Known limits

- **Reading the NTFS Master File Table** (how *Everything* indexes a drive in about a second)
  needs administrator rights, so Seek uses the directory walker. A small elevated helper
  service would be the next step if first-run time on big drives matters.
- **Network drives** are indexed when connected, but some network shares don't send
  change notifications. Those refresh on the next rescan (*Re-index now* in Settings or the tray).
- **Case-only renames made in Explorer** (`report.pdf` → `Report.pdf`) keep the old
  spelling in results until the next rescan; renames made in Seek (F2) show at once.
- **File names that aren't valid Unicode** (rare, unpaired UTF-16 surrogates) are stored
  approximately, so live updates can miss them until the next full scan.
- **Duplicates** are matched by name and size, not by content.
