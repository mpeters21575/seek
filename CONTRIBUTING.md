# Contributing to Seek

Thanks for helping. Seek is open source under the MIT license; the maintainer
reviews and approves every change before it is merged.

## How changes get in

1. **Open an issue first** for anything bigger than a small fix, and wait for a
   go-ahead. That avoids work on something that won't be merged.
2. **Fork, branch, and open a pull request** against `main`. Keep it to one topic.
3. **CI must pass**: tests and clippy on Windows, engine tests on Linux.
4. **The maintainer reviews it.** Only the maintainer can approve and merge
   (`.github/CODEOWNERS`). Expect questions and change requests; a pull request
   can be declined if it doesn't fit the project.

By opening a pull request you agree that your contribution is licensed under the
MIT license, like the rest of the project.

## What we care about

Seek runs all day in the tray. A change is judged on:

- **Speed**: search must stay at a few milliseconds per keystroke. If you touch
  `seek-core/src/search.rs`, `index.rs` or `engine.rs`, run the benchmark before
  and after: `cargo run --release -p seek-core --example bench -- <a big folder>`.
- **Memory**: no unbounded caches or lists. For engine changes, run the soak test
  and include the numbers: `cargo run --release -p seek-core --example soak -- <folder> <scratch dir>`.
- **Robustness**: everything that reads files must cope with damaged, huge or
  hostile input without panicking, hanging or allocating without limit. Add a
  test with a bad file.
- **No blocking the UI**: Tauri commands are `async`, and file access happens on
  blocking threads, never while holding the index or history lock.
- **Privacy**: nothing leaves the user's PC. No telemetry, no network calls.
- **Small**: think twice before adding a dependency.

## Building

```bash
cargo fmt --all
cargo test -p seek-core
cargo clippy --workspace --all-targets -- -D warnings
```

The app needs Windows (or cross-compiles from macOS/Linux; see README → *Build*).
The UI can be worked on in any browser with sample data: serve
`crates/seek-app/ui` (`python3 -m http.server`) and open `index.html` or
`settings.html`.

## Style

- Run `cargo fmt` (settings in `rustfmt.toml`); CI checks it.
- Comments explain *why*, not what.
- UI text is short and plain; follow the existing wording.
