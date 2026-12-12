import json, soundfile as sf
from kokoro_onnx import Kokoro
K = 'kokoro/'  # kokoro-v1.0.onnx and voices-v1.0.bin from huggingface.co/fastrtc/kokoro-onnx
k = Kokoro(K + 'kokoro-v1.0.onnx', K + 'voices-v1.0.bin')
LINES = [
    (0.3, "Still waiting for Windows search?"),
    (3.6, "Meet Seek."),
    (5.4, "Press Control Space. Anywhere."),
    (8.0, "Type three letters, and every file, folder and app is right there. In milliseconds."),
    (12.7, "Duplicates fold into one row, with every copy in view."),
    (16.7, "Press space for a full preview. Word, Excel, PowerPoint. No Office needed."),
    (21.5, "Even the old Office files from the nineties."),
    (25.0, "Tab through files, folders, apps and recent. Add dot P D F, and only PDFs are left."),
    (29.8, "Hidden files are marked, so nothing surprises you."),
    (32.9, "Downloaded a program? Seek asks before it runs. Your passwords and keys are never read."),
    (36.9, "Every setting explains itself, and IT can lock them for the whole company."),
    (41.8, "Seek shows what it's indexing, and updates itself in one click."),
    (46.1, "Dark, light, or follow Windows. Your colours, your logo."),
    (50.4, "Seek. Free, open source, and nothing leaves your PC."),
]
out = []
for i, (t, text) in enumerate(LINES):
    a, sr = k.create(text, voice='af_heart', speed=1.08, lang='en-us')
    sf.write(f'v{i}.wav', a, sr)
    out.append({'i': i, 't': t, 'dur': round(len(a) / sr, 2), 'text': text})
    print(i, t, round(len(a) / sr, 2), text)
json.dump(out, open('voice.json', 'w'))
