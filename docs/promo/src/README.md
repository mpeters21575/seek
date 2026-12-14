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

Timeline (67.75 s): search box 0–3.5 s, logo 3.4, hotkey 5.3, typing 7.9, duplicates 12.6,
Quick Look 16.6, old Office files 21.4, scopes 24.9, pills and Exclude 27.5, regex 31.6, Git 34.0,
documents as a page 38.6, hidden files 42.7, run question 45.9, settings 49.8, indexer and update
54.5, themes 59.0, end card 62.9. Everything from the scopes to the settings sits in a gap in
`stage.html` (`CUT`, `GAP`); the scenes before and after it run on the original clock.
