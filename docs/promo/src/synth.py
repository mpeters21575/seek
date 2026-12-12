import json, wave, sys
import numpy as np

SR = 48000
DUR = float(sys.argv[1]) if len(sys.argv) > 1 else 63.75
N = int(SR * DUR)
rng = np.random.default_rng(3)
BPM = 112
BEAT = 60 / BPM
START = 3.4            # the drop: logo reveal
END_HIT = 59.15         # end card impact


def t_axis(n):
    return np.arange(n) / SR


def midi(n):
    return 440 * 2 ** ((n - 69) / 12)


def place(buf, sig, at, gain=1.0):
    i = int(at * SR)
    if i >= len(buf):
        return
    j = min(len(buf), i + len(sig))
    buf[i:j] += sig[: j - i] * gain


def band(sig, lo, hi):
    f = np.fft.rfft(sig)
    fr = np.fft.rfftfreq(len(sig), 1 / SR)
    m = (fr >= lo) & (fr <= hi)
    soft = np.where(m, 1.0, 0.0)
    return np.fft.irfft(f * soft, len(sig))


def env(n, a, r, sustain=True):
    e = np.ones(n)
    ai = max(1, int(a * SR))
    ri = max(1, int(r * SR))
    e[:ai] = np.linspace(0, 1, ai)
    e[-ri:] *= np.linspace(1, 0, ri)
    return e


# ---------- instruments ----------
def pad_note(f, dur):
    n = int(dur * SR)
    t = t_axis(n)
    s = np.zeros(n)
    for det in (-0.12, 0.0, 0.11):
        ff = f * 2 ** (det / 12)
        for h in range(1, 9):
            s += np.sin(2 * np.pi * ff * h * t + h) / h ** 1.6
    trem = 1 + 0.08 * np.sin(2 * np.pi * 0.3 * t)
    return s * env(n, 0.6, 0.9) * trem * 0.05


def bass_note(f, dur):
    n = int(dur * SR)
    t = t_axis(n)
    s = np.sin(2 * np.pi * f * t) + 0.35 * np.sin(4 * np.pi * f * t) + 0.12 * np.sin(6 * np.pi * f * t)
    e = np.exp(-t * 3.2) * env(n, 0.006, 0.03)
    return s * e * 0.32


def kick():
    n = int(0.42 * SR)
    t = t_axis(n)
    f = 45 + 95 * np.exp(-t * 28)
    ph = 2 * np.pi * np.cumsum(f) / SR
    s = np.sin(ph) * np.exp(-t * 7.5)
    s[: int(0.003 * SR)] += rng.normal(0, 0.4, int(0.003 * SR))
    return s * 0.9


def clap():
    n = int(0.25 * SR)
    t = t_axis(n)
    s = band(rng.normal(0, 1, n), 900, 5000) * np.exp(-t * 18)
    return s * 0.35


def hat(open_=False):
    n = int((0.18 if open_ else 0.05) * SR)
    t = t_axis(n)
    s = band(rng.normal(0, 1, n), 7000, 16000) * np.exp(-t * (14 if open_ else 70))
    return s * 0.16


def riser(dur):
    n = int(dur * SR)
    t = t_axis(n)
    p = t / dur
    noise = band(rng.normal(0, 1, n), 1500, 9000) * p ** 2.2 * 0.22
    f = 200 * 2 ** (p * 3)
    tone = np.sin(2 * np.pi * np.cumsum(f) / SR) * p ** 2 * 0.05
    return noise + tone


def impact():
    n = int(2.2 * SR)
    t = t_axis(n)
    boom = np.sin(2 * np.pi * (38 + 40 * np.exp(-t * 6)) * t) * np.exp(-t * 2.2) * 0.9
    crash = band(rng.normal(0, 1, n), 3000, 14000) * np.exp(-t * 2.8) * 0.18
    return boom + crash


def whoosh(dur=0.7, lo=300, hi=4000):
    n = int(dur * SR)
    t = t_axis(n)
    shape = np.sin(np.pi * t / dur) ** 2
    return band(rng.normal(0, 1, n), lo, hi) * shape * 0.28


def click():
    n = int(0.03 * SR)
    t = t_axis(n)
    s = band(rng.normal(0, 1, n), 2000, 9000) * np.exp(-t * 260) * 0.5
    s += np.sin(2 * np.pi * 1900 * t) * np.exp(-t * 400) * 0.25
    return s


def thunk():
    n = int(0.12 * SR)
    t = t_axis(n)
    s = np.sin(2 * np.pi * 180 * t) * np.exp(-t * 40) * 0.6
    c = click()
    s[: len(c)] += c * 0.8
    return s


def pop():
    n = int(0.12 * SR)
    t = t_axis(n)
    f = 520 + 900 * (t / 0.12)
    return np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-t * 30) * 0.35


def shimmer():
    out = np.zeros(int(1.6 * SR))
    for k, m in enumerate((88, 93, 96, 100)):
        n = int(1.2 * SR)
        t = t_axis(n)
        s = np.sin(2 * np.pi * midi(m) * t) * np.exp(-t * 3.5) * 0.08
        place(out, s, k * 0.07)
    return out


# ---------- music ----------
music = np.zeros(N)
# intro: uneasy drone and a ticking clock
t = t_axis(int(START * SR))
drone = (np.sin(2 * np.pi * 55 * t) + 0.5 * np.sin(2 * np.pi * 58.3 * t)) * 0.08 * np.linspace(0.2, 1, len(t))
place(music, drone, 0)
for k in range(int(START / 0.5)):
    place(music, hat() * 0.9, k * 0.5)
place(music, riser(1.4), START - 1.4)

chords = [(57, 60, 64), (53, 57, 60), (48, 52, 55), (55, 59, 62)]   # Am F C G
bar = 4 * BEAT
music_end = END_HIT
k = 0
at = START
while at < music_end:
    ch = chords[k % 4]
    dur = min(2 * bar, music_end - at + 0.8)
    for m in ch:
        place(music, pad_note(midi(m), dur + 0.6), at)
    root = midi(ch[0] - 24)
    b = 0
    while b < 16 and at + b * BEAT / 2 < music_end:
        place(music, bass_note(root, BEAT / 2 * 0.95), at + b * BEAT / 2, 0.9 if b % 2 == 0 else 0.6)
        b += 1
    at += 2 * bar
    k += 1

beat_t = START
i = 0
while beat_t < END_HIT - 0.05:
    place(music, kick(), beat_t)
    if i % 4 in (1, 3) and beat_t > 5.0:
        place(music, clap(), beat_t)
    if beat_t > 6.9:
        place(music, hat(), beat_t + BEAT / 2)
        if i % 4 == 3:
            place(music, hat(True), beat_t + BEAT / 2, 0.8)
    beat_t += BEAT
    i += 1
# outro: held chord and the hit
place(music, riser(0.9), END_HIT - 0.9, 0.8)
for m in (57, 60, 64, 69):
    place(music, pad_note(midi(m), DUR - END_HIT), END_HIT, 1.2)
place(music, bass_note(midi(33), 2.5), END_HIT, 1.2)

# simple reverb on the music bus
ir_n = int(1.8 * SR)
ir = rng.normal(0, 1, ir_n) * np.exp(-t_axis(ir_n) * 3.2) * 0.03
L = 1 << int(np.ceil(np.log2(N + ir_n)))
wet = np.fft.irfft(np.fft.rfft(music, L) * np.fft.rfft(ir, L), L)[:N]
music = music + wet * 0.6

# ---------- effects ----------
fx = np.zeros(N)
place(fx, whoosh(0.9, 200, 2500), 2.7)
place(fx, impact(), START, 0.9)
place(fx, shimmer(), 4.0)
place(fx, thunk(), 6.0)
place(fx, thunk(), 6.15)
place(fx, whoosh(0.9, 250, 5000), 6.75)
for at, kind in json.load(open('sfx.json')):
    place(fx, click() if kind == 'click' else thunk(), at, 0.9)
for at in (9.6, 13.6, 18.7, 22.2, 26.9, 30.2):
    place(fx, pop(), at)
place(fx, whoosh(0.6, 400, 6000), 12.5, 0.7)
place(fx, whoosh(0.5, 500, 7000), 18.0)
place(fx, whoosh(0.5, 500, 7000), 21.4)
place(fx, whoosh(0.8, 300, 5000), 24.8)
place(fx, whoosh(0.8, 300, 5000), 29.15)
place(fx, whoosh(0.8, 200, 4000), 32.7)
place(fx, impact(), END_HIT, 1.0)
place(fx, shimmer(), 33.8, 1.2)
place(fx, shimmer(), 28.5, 0.6)

# fade out
fade = int(1.5 * SR)
for x in (music, fx):
    x[-fade:] *= np.linspace(1, 0, fade)


def write(name, x, width=0.0):
    x = x / max(1e-9, np.max(np.abs(x))) * 0.89
    # fake stereo: tiny delay on the right channel
    d = int(0.011 * SR)
    r = np.concatenate([np.zeros(d), x[:-d]]) * width + x * (1 - width)
    st = np.stack([x, r], 1)
    pcm = (st * 32767).astype('<i2')
    with wave.open(name, 'wb') as w:
        w.setnchannels(2); w.setsampwidth(2); w.setframerate(SR); w.writeframes(pcm.tobytes())


write('music.wav', music, 0.35)
write('fx.wav', fx, 0.15)
print('ok', DUR)
