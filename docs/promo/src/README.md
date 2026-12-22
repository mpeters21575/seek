# Promo video source

`../seek-promo.mp4` is rendered from these files: `./build.sh` rebuilds it.

- `timeline.json`: when each scene starts, in seconds. The picture, the voice and the music all
  read it, so moving a scene is one edit here.
- `stage.html` + `stage.js`: the 1080×1920 stage with a `render(t)` function. A three.js world
  (the cloud of files, the floor, the app icon in 3D, small props) with the real
  `crates/seek-app/ui` placed in it as CSS 3D panels. One camera drives both, so the launcher
  and the 3D objects move together. Camera moves are the `KEYS` list in `stage.js`.
- `stagehook.js`: adds legacy Office files to the browser mock and lets the recorder send
  indexer and update events.
- `record.js`: steps through the timeline at 30 fps, types into the launcher, and screenshots
  each frame (Playwright). `ONLY=7.5,12 node record.js` renders just those seconds, to check a
  scene without a full run.
- `synth.py`: music and sound effects, generated in code. `voice.py`: the voice-over (Kokoro,
  voice `af_heart`).

`build.sh` fetches three.js from npm into `vendor/` on the first run; it is not committed.

Scenes (58 s): flight through the files 0, icon 3.0, hotkey 4.6, typing 6.3, duplicates 10.6,
Quick Look 12.9, old Office files 16.3, scopes 18.5, pills and Exclude 20.3, regex 23.7,
wildcards 25.6, Git 28.4, documents as a page 32.6, hidden files 35.6, run question 37.6,
settings 41.9, indexer and update 45.8, themes 49.7, end card 53.2.
