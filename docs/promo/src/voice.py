import json, soundfile as sf
from kokoro_onnx import Kokoro
K = 'kokoro/'  # kokoro-v1.0.onnx and voices-v1.0.bin from huggingface.co/fastrtc/kokoro-onnx
k = Kokoro(K + 'kokoro-v1.0.onnx', K + 'voices-v1.0.bin')
T = json.load(open('timeline.json'))
LINES = [  # scene, seconds into it, text
    ('hook', 0.3, "Four hundred thousand files. You need one."),
    ('logo', 0.3, "Meet Seek."),
    ('keys', 0.1, "Control Space. Anywhere."),
    ('type', 0.2, "Three letters, and every file, folder and app is there. In milliseconds."),
    ('dups', 0.1, "Duplicates fold into one row."),
    ('ql', 0.1, "Space opens a full preview. No Office needed."),
    ('old', 0.1, "Even files from the nineties."),
    ('scopes', 0.1, "Tab through the scopes."),
    ('pills', 0.1, "Every word becomes a pill. Flip one to exclude it."),
    ('regex', 0.1, "Match names with a regex."),
    ('wild', 0.1, "Or a simple wildcard."),
    ('git', 0.1, "A Git repository is one result, its history a space away."),
    ('page', 0.1, "PDF and Word preview as a real page."),
    ('hidden', 0.1, "Hidden files are marked."),
    ('run', 0.1, "A download? Seek asks before it runs, and never reads your passwords."),
    ('settings', 0.1, "Every setting explains itself, and IT can lock them all."),
    ('index', 0.1, "It shows what it's indexing, and updates itself in one click."),
    ('themes', 0.1, "Dark, light, your colours. Right down to the icons."),
    ('end', 1.0, "Seek. Free, open source, and nothing leaves your PC."),
]
out = []
for i, (scene, off, text) in enumerate(LINES):
    t = round(T[scene] + off, 2)
    a, sr = k.create(text, voice='af_heart', speed=1.1, lang='en-us')
    sf.write(f'v{i}.wav', a, sr)
    out.append({'i': i, 't': t, 'dur': round(len(a) / sr, 2), 'text': text})
    print(i, t, round(len(a) / sr, 2), text)
json.dump(out, open('voice.json', 'w'))
