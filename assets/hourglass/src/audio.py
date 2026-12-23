"""Hourglass's music and sound effects, synthesized: assets/hourglass/music/*.ogg and sfx/*.ogg.

PixelLab's music and sound tools need a higher subscription tier than the account has, so
these are made here. One theme (eight bars in D minor over Dm, Bb, F, C) is arranged six
ways: `theme` for the title cards, then a variation for each set piece. Each is an exact
loop: three passes are rendered and the middle one kept, so the echoes and note tails of
the previous pass carry over the loop point. While time runs back the game ducks the
music and plays the reverse whoosh. Run from this folder: python audio.py (needs numpy,
scipy, ffmpeg with libvorbis).
"""
import os, subprocess
import numpy as np
from scipy.signal import lfilter, butter
from sprites import OUT, BUILD

SR = 44100
rng = np.random.default_rng(90)


def hz(midi):
    return 440.0 * 2 ** ((midi - 69) / 12)


def env(n, a, d, s, r, sustain_len):
    """ADSR in samples."""
    e = np.zeros(n)
    a, d, r = max(1, int(a * SR)), max(1, int(d * SR)), max(1, int(r * SR))
    hold = max(0, int(sustain_len * SR) - a - d)
    seg = [np.linspace(0, 1, a, endpoint=False), np.linspace(1, s, d, endpoint=False), np.full(hold, s), np.linspace(s, 0, r)]
    x = np.concatenate(seg)[:n]
    e[:len(x)] = x
    return e


def lowpass(x, cutoff, order=2):
    b, a = butter(order, min(cutoff, SR / 2 - 100) / (SR / 2))
    return lfilter(b, a, x)


def highpass(x, cutoff, order=2):
    b, a = butter(order, cutoff / (SR / 2), btype="high")
    return lfilter(b, a, x)


def bandpass(x, lo, hi, order=2):
    b, a = butter(order, [lo / (SR / 2), hi / (SR / 2)], btype="band")
    return lfilter(b, a, x)


def t_of(n):
    return np.arange(n) / SR


# ---- instruments: each returns a mono buffer for one note ---------------------------------

def saw(f, t):
    return 2 * ((f * t) % 1) - 1


def pad(f, dur, bright=1800):
    n = int((dur + 1.2) * SR); t = t_of(n)
    x = sum(saw(f * d, t) for d in (0.996, 1.0, 1.004)) / 3 + 0.5 * saw(f / 2, t)
    return lowpass(x, bright) * env(n, 0.5, 0.3, 0.8, 1.2, dur) * 0.25


def pluck(f, dur, bright=3000):
    n = int((dur + 0.6) * SR); t = t_of(n)
    x = (2 * np.abs(2 * ((f * t) % 1) - 1) - 1) + 0.3 * np.sin(2 * np.pi * 2 * f * t)
    return lowpass(x, bright) * np.exp(-t * 5.0) * 0.4


def lead(f, dur, duty=0.3, bright=2600, vib=5.0):
    n = int((dur + 0.25) * SR); t = t_of(n)
    ph = f * t + 0.004 * f * np.sin(2 * np.pi * vib * t) * np.clip(t * 2, 0, 1) / vib
    x = np.where((ph % 1) < duty, 1.0, -1.0)
    return lowpass(x, bright) * env(n, 0.02, 0.15, 0.7, 0.2, dur) * 0.18


def soft(f, dur):
    n = int((dur + 0.5) * SR); t = t_of(n)
    x = np.sin(2 * np.pi * f * t) + 0.2 * np.sin(2 * np.pi * 2 * f * t)
    return x * env(n, 0.06, 0.2, 0.75, 0.5, dur) * 0.22


def bell(f, dur):
    n = int(2.5 * SR); t = t_of(n)
    x = sum(a * np.sin(2 * np.pi * f * r * t) * np.exp(-t * k) for r, a, k in ((1, 1, 1.6), (2.76, 0.4, 3.0), (5.4, 0.2, 5.0)))
    return x * np.minimum(1, t * 400) * 0.16


def bass(f, dur, bright=600):
    n = int((dur + 0.15) * SR); t = t_of(n)
    x = np.sin(2 * np.pi * f * t) + 0.35 * saw(f, t)
    return lowpass(x, bright) * env(n, 0.005, 0.1, 0.8, 0.12, dur) * 0.35


def kick(_f=0, _dur=0):
    n = int(0.35 * SR); t = t_of(n)
    f = 45 + 80 * np.exp(-t * 30)
    return np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-t * 9) * 0.6


def tom(_f=0, _dur=0):
    n = int(0.6 * SR); t = t_of(n)
    f = 70 + 40 * np.exp(-t * 12)
    return np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-t * 5) * 0.45


def hat(_f=0, _dur=0):
    n = int(0.08 * SR); t = t_of(n)
    return highpass(rng.standard_normal(n), 7000) * np.exp(-t * 60) * 0.12


def tick(_f=0, _dur=0):
    n = int(0.05 * SR); t = t_of(n)
    return bandpass(rng.standard_normal(n), 2500, 5000) * np.exp(-t * 120) * 0.25


def anvil(_f=0, _dur=0):
    n = int(1.2 * SR); t = t_of(n)
    x = sum(a * np.sin(2 * np.pi * fr * t) * np.exp(-t * k) for fr, a, k in ((1180, 1, 4), (2710, 0.6, 6), (4130, 0.4, 9), (5560, 0.25, 12)))
    x += highpass(rng.standard_normal(n), 3000) * np.exp(-t * 80) * 0.5
    return x * 0.18


# ---- the theme ------------------------------------------------------------------------------

D, F, A, C, E, G, Bb = 62, 65, 69, 60, 64, 67, 58
CHORDS = [(D, F, A), (Bb, D, F), (F, A, C + 12), (C, E, G)] * 2       # Dm Bb F C, twice
ROOTS = [D, Bb, F, C] * 2
# The melody: (midi, eighths) per bar.
MELODY = [
    [(69, 2), (74, 2), (77, 3), (76, 1)],
    [(74, 4), (72, 2), (70, 2)],
    [(69, 2), (72, 2), (77, 2), (81, 2)],
    [(79, 4), (76, 2), (72, 2)],
    [(81, 3), (79, 1), (77, 2), (76, 2)],
    [(74, 2), (77, 2), (74, 4)],
    [(72, 2), (69, 2), (72, 2), (77, 2)],
    [(76, 4), (74, 4)],
]
# Dawn is the theme in D major over D, G, Bm, A.
MAJOR = {65: 66, 77: 78, 60: 61, 72: 73, 70: 71, 58: 59, 82: 83}
DAWN_CHORDS = [(62, 66, 69), (55, 59, 62), (59, 62, 66), (57, 61, 64)] * 2
DAWN_ROOTS = [62, 55, 59, 57] * 2


class Song:
    def __init__(self, bpm, bars=8):
        self.eighth = int(round(60 / bpm / 2 * SR))
        self.bars = bars
        self.length = self.eighth * 8 * bars
        self.buf = np.zeros((3 * self.length + 3 * SR, 2))

    def add(self, voice, midi, at_eighth, eighths, gain=1.0, pan=0.0, **kw):
        dur = eighths * self.eighth / SR
        for p in range(3):
            x = voice(hz(midi), dur, **kw) * gain
            i = p * self.length + at_eighth * self.eighth
            l, r = np.cos((pan + 1) * np.pi / 4), np.sin((pan + 1) * np.pi / 4)
            self.buf[i:i + len(x), 0] += x * l * 1.414
            self.buf[i:i + len(x), 1] += x * r * 1.414

    def echo(self, eighths, feedback=0.4, mix=0.35):
        d = eighths * self.eighth
        wet = np.zeros_like(self.buf)
        tap = self.buf.copy()
        for k in range(1, 6):
            tap = np.roll(tap, d, axis=0) * feedback
            tap[:d] = 0
            wet += tap[:, ::-1] if k % 2 else tap
        self.buf += wet * mix

    def loop(self, peak=0.8):
        x = self.buf[self.length:2 * self.length]
        x = x - x.mean(axis=0)
        return x / np.abs(x).max() * peak


def melody(s, voice, transpose=0, bars=range(8), notes=MELODY, gain=1.0, pan=0.0, offset=0, **kw):
    for b in bars:
        at = offset + b * 8
        for midi, ln in notes[b]:
            s.add(voice, midi + transpose, at, ln, gain, pan, **kw)
            at += ln


def chords(s, voice, chords_=CHORDS, gain=1.0, transpose=0, **kw):
    for b, ch in enumerate(chords_):
        for k, m in enumerate(ch):
            s.add(voice, m + transpose, b * 8, 8, gain, pan=(k - 1) * 0.4, **kw)


def theme():
    s = Song(90)
    chords(s, pad, gain=0.8)
    for b, r in enumerate(ROOTS):
        for e in range(0, 8, 2):
            s.add(bass, r - 24, b * 8 + e, 2, 0.8)
        ch = CHORDS[b]
        for e in range(8):
            s.add(pluck, ch[(e * 2) % 3] + 12, b * 8 + e, 1, 0.45, pan=0.3)
        s.add(kick, 0, b * 8, 1, 0.6); s.add(kick, 0, b * 8 + 4, 1, 0.5)
        for e in (2, 6):
            s.add(hat, 0, b * 8 + e, 1, 0.8, pan=-0.2)
    melody(s, lead, gain=1.0)
    s.echo(3, 0.3, 0.25)
    return s.loop()


def clifftop():
    s = Song(84)
    chords(s, pad, gain=0.9, transpose=-12, bright=900)
    for b, r in enumerate(ROOTS):
        s.add(soft, r - 24, b * 8, 8, 1.0)
        s.add(tom, 0, b * 8, 1, 0.7)
        if b % 2:
            s.add(tom, 0, b * 8 + 5, 1, 0.5)
    melody(s, lead, bars=(0, 2, 4, 6), gain=0.9, bright=1600)
    s.echo(4, 0.45, 0.4)
    return s.loop()


def shaft():
    s = Song(92)
    for b, r in enumerate(ROOTS):
        for e in range(8):
            s.add(bass, r - 24 + (12 if e in (3, 7) else 0), b * 8 + e, 1, 0.9)
            s.add(tick, 0, b * 8 + e, 1, 0.6 if e % 2 else 0.3, pan=0.4 if e % 2 else -0.4)
        s.add(kick, 0, b * 8, 1, 0.7)
        s.add(pad, CHORDS[b][0] - 12, b * 8, 8, 0.4, bright=700)
    melody(s, pluck, transpose=-12, gain=1.2, bright=2200)
    s.echo(3, 0.3, 0.2)
    return s.loop()


def caverns():
    s = Song(72)
    chords(s, pad, gain=0.6, bright=1200)
    for b, ch in enumerate(CHORDS):
        for e in range(8):
            s.add(bell, ch[(e * 2) % 3] + 12, b * 8 + e, 1, 0.55 if e % 2 else 0.8, pan=((e % 4) - 1.5) * 0.4)
        s.add(soft, ROOTS[b] - 24, b * 8, 8, 0.9)
    melody(s, soft, bars=(0, 1, 4, 5), gain=0.9)
    s.echo(3, 0.5, 0.5)
    return s.loop()


def forge():
    s = Song(112, bars=16)
    for half in (0, 64):
        for b, r in enumerate(ROOTS):
            at = half + b * 8
            for e in range(8):
                s.add(bass, r - 24 + (12 if e % 2 else 0), at + e, 1, 1.0, bright=900)
            for e in (0, 4):
                s.add(kick, 0, at + e, 1, 0.9)
            for e in (2, 6):
                s.add(anvil, 0, at + e, 1, 0.9, pan=0.3)
            for e in range(1, 8, 2):
                s.add(hat, 0, at + e, 1, 0.7)
            s.add(pad, CHORDS[b][0] - 12, at, 8, 0.5, bright=1100)
        melody(s, lead, gain=1.0, duty=0.5, bright=3200, offset=half)
        melody(s, lead, transpose=-5 if half == 0 else 12, gain=0.45, duty=0.5, bright=2000, pan=-0.4, offset=half)
    s.echo(2, 0.25, 0.2)
    return s.loop()


def dawn():
    s = Song(80)
    major = [[(MAJOR.get(m, m), ln) for m, ln in bar] for bar in MELODY]
    chords(s, pad, chords_=DAWN_CHORDS, gain=0.8, bright=2400)
    for b, ch in enumerate(DAWN_CHORDS):
        for e in range(8):
            s.add(pluck, ch[(e * 2) % 3] + 12, b * 8 + e, 1, 0.35, pan=0.3, bright=4000)
        s.add(soft, DAWN_ROOTS[b] - 12, b * 8, 8, 0.8)
    melody(s, soft, notes=major, transpose=12, gain=0.8)
    melody(s, bell, notes=major, gain=0.5, pan=-0.3)
    s.echo(3, 0.4, 0.35)
    return s.loop()


# ---- sound effects ----------------------------------------------------------------------------

def fade_out(x, seconds=0.02):
    n = int(seconds * SR)
    x[-n:] *= np.linspace(1, 0, n)
    return x


def sfx_pick():
    n = int(0.4 * SR); t = t_of(n)
    ring = sum(a * np.sin(2 * np.pi * f * t) * np.exp(-t * k) for f, a, k in ((2120, 1, 18), (3390, 0.7, 25), (5230, 0.4, 35), (7010, 0.2, 45)))
    crunch = lowpass(rng.standard_normal(n), 2500) * np.exp(-t * 40)
    return fade_out((ring * 0.6 + crunch * 0.5) * np.minimum(1, t * 2000))


def sfx_bomb():
    n = int(1.8 * SR); t = t_of(n)
    thump = np.sin(2 * np.pi * np.cumsum(30 + 90 * np.exp(-t * 8)) / SR) * np.exp(-t * 3)
    blast = lowpass(rng.standard_normal(n), 900) * np.exp(-t * 2.5) * 2.0
    crack = highpass(rng.standard_normal(n), 2000) * np.exp(-t * 30) * 0.5
    return fade_out((thump + blast + crack) * np.minimum(1, t * 3000))


def sfx_thunder():
    n = int(4.5 * SR); t = t_of(n)
    crack = highpass(rng.standard_normal(n), 1500) * np.exp(-t * 12) * 0.8
    brown = np.cumsum(rng.standard_normal(n)); brown = highpass(brown, 20); brown /= np.abs(brown).max()
    rumble = lowpass(brown, 250) * 6
    swell = np.exp(-((t - 0.6) / 1.3) ** 2) + 0.6 * np.exp(-((t - 2.0) / 1.0) ** 2)
    roll = 1 + 0.5 * np.sin(2 * np.pi * 3.2 * t) * np.sin(2 * np.pi * 0.7 * t)
    return fade_out(crack + rumble * swell * roll, 0.3)


def sfx_whoosh_reverse():
    """A whoosh played backwards: it swells from nothing and stops dead, with a glassy chime
    that rises into it. The hourglass turning time back."""
    n = int(1.4 * SR); t = t_of(n)
    noise = rng.standard_normal(n)
    # A forward whoosh: a band sweeping down and dying away. Then reversed.
    centre = 3000 * np.exp(-t * 2.2) + 300
    out = np.zeros(n)
    for k in range(0, n, 2048):
        seg = noise[k:k + 2048 + 512]
        c = centre[k]
        out[k:k + 2048] += bandpass(seg, c * 0.6, min(c * 1.6, SR / 2 - 200))[:len(out[k:k + 2048])]
    whoosh = out * np.exp(-t * 3.0)
    chime = sum(a * np.sin(2 * np.pi * f * t) * np.exp(-t * 4) for f, a in ((1568, 0.3), (2349, 0.2), (3136, 0.12)))
    x = (whoosh * 1.4 + chime)[::-1]
    return fade_out(x, 0.01)


# ---- output ---------------------------------------------------------------------------------

def write_ogg(x, path, quality=3, peak=None):
    x = np.asarray(x, dtype=np.float64)
    if x.ndim == 1:
        x = x[:, None]
    if peak:
        x = x / np.abs(x).max() * peak
    wav = os.path.join(BUILD, os.path.basename(path) + ".wav")
    import wave
    with wave.open(wav, "wb") as w:
        w.setnchannels(x.shape[1]); w.setsampwidth(2); w.setframerate(SR)
        w.writeframes((np.clip(x, -1, 1) * 32767).astype("<i2").tobytes())
    os.makedirs(os.path.dirname(path), exist_ok=True)
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", wav, "-c:a", "libvorbis", "-q:a", str(quality), "-map_metadata", "-1", path], check=True)


if __name__ == "__main__":
    for name, make in (("theme", theme), ("clifftop", clifftop), ("shaft", shaft), ("caverns", caverns), ("forge", forge), ("dawn", dawn)):
        x = make()
        write_ogg(x, f"{OUT}/music/{name}.ogg")
        print("music", name, round(len(x) / SR, 2), "s")
    for name, make in (("pick", sfx_pick), ("bomb", sfx_bomb), ("thunder", sfx_thunder), ("whoosh_reverse", sfx_whoosh_reverse)):
        write_ogg(make(), f"{OUT}/sfx/{name}.ogg", quality=4, peak=0.9)
        print("sfx", name)
