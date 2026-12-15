#!/usr/bin/env bash
# Rebuilds docs/promo/seek-promo.mp4. Needs node + npm + playwright (Chromium), python3 with
# numpy, soundfile and kokoro-onnx, ffmpeg, and the Kokoro model files in ./kokoro.
# Scene times live in timeline.json; the picture, the voice and the music all read them.
set -euo pipefail
cd "$(dirname "$0")"
ln -sfn "${UI:-../../../crates/seek-app/ui}" ui   # the real launcher, with its browser mock
THREE=0.170.0                                    # three.js draws the 3D world; fetched once, not committed
if [ ! -f vendor/three.module.min.js ]; then
  mkdir -p vendor && npm pack --silent three@$THREE --pack-destination vendor >/dev/null
  tar -xzf vendor/three-$THREE.tgz -C vendor --strip-components=1 package/build/three.module.min.js package/examples/jsm/renderers/CSS3DRenderer.js package/examples/jsm/environments/RoomEnvironment.js
  mv vendor/build/three.module.min.js vendor/examples/jsm/renderers/CSS3DRenderer.js vendor/examples/jsm/environments/RoomEnvironment.js vendor/
  rm -rf vendor/build vendor/examples vendor/three-$THREE.tgz
fi
python3 -m http.server 5393 --bind 127.0.0.1 >/dev/null 2>&1 & SRV=$!
trap 'kill $SRV; rm -f ui' EXIT
sleep 1
node record.js                                   # frames/*.jpg and sfx.json
python3 synth.py                                 # music.wav and fx.wav
python3 voice.py                                 # v0..v18.wav and voice.json
ins=""; f=""; mix=""
n=$(python3 -c "import json;print(len(json.load(open('voice.json'))))")
for i in $(seq 0 $((n - 1))); do
  t=$(python3 -c "import json;print(int(json.load(open('voice.json'))[$i]['t']*1000))")
  ins="$ins -i v$i.wav"; f="$f[$((i + 3)):a]aresample=48000,aformat=channel_layouts=stereo,adelay=${t}|${t}[v$i];"; mix="$mix[v$i]"
done
ffmpeg -y -loglevel error -framerate 30 -i frames/%05d.jpg -i music.wav -i fx.wav $ins -filter_complex \
  "${f}${mix}amix=inputs=$n:normalize=0,highpass=f=80,acompressor=threshold=0.1:ratio=3:attack=5:release=80,volume=1.6,asplit=2[vo][key];[1:a]volume=0.5[m0];[m0][key]sidechaincompress=threshold=0.03:ratio=8:attack=20:release=350[m];[2:a]volume=0.75[fx];[m][fx][vo]amix=inputs=3:normalize=0,alimiter=limit=0.95,loudnorm=I=-14:TP=-1.5:LRA=11[a]" \
  -map 0:v -map "[a]" -c:v libx264 -preset slow -crf 16 -pix_fmt yuv420p -c:a pcm_s16le -shortest master.mov
# Two passes at ~1.1 Mbit/s keep the file under 10 MB, so GitHub plays it in the browser.
enc="-c:v libx264 -preset slow -b:v 1100k -maxrate 1900k -bufsize 3000k"
ffmpeg -y -loglevel error -i master.mov $enc -pass 1 -an -f mp4 /dev/null
ffmpeg -y -loglevel error -i master.mov $enc -pass 2 -pix_fmt yuv420p -profile:v high -c:a aac -b:a 128k -ar 48000 -movflags +faststart ../seek-promo.mp4
rm -f ffmpeg2pass-*
ls -la ../seek-promo.mp4
