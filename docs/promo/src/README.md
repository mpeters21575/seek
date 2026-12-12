# Promo video source

`../seek-promo.mp4` is rendered from these files: `./build.sh` rebuilds it.

- `stage.html`: the 1080×1920 stage (background, captions, chips, logo, end card) with a
  `render(t)` function. The launcher in it is the real `crates/seek-app/ui`, in iframes.
- `stagehook.js`: adds legacy Office files to the browser mock and lets the recorder send
  indexer and update events.
- `record.js`: steps through the timeline at 30 fps, types into the launcher, and screenshots
  each frame (Playwright).
- `synth.py`: music and sound effects, generated in code. `voice.py`: the voice-over (Kokoro,
  voice `af_heart`).

Timeline: search box 0–3.5 s, logo 3.4, hotkey 5.3, typing 7.9, duplicates 12.6,
Quick Look 16.6, old Office files 21.4, hidden files 24.9, run question 28.5, indexer and update
32.5, themes 36.8, end card 40.6. The 0.7.0 scenes sit in a gap in `stage.html` (`CUT`, `GAP`).
