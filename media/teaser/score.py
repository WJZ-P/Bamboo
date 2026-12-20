"""Original cue: 'One tick' — 120 BPM, 24 bars. Synthesized at 48 kHz, no sample packs."""

import os
import wave
from pathlib import Path

import numpy as np

f = 48000
length = 48
audio = np.zeros((length * f, 2))
fx = audio.copy()
rng = np.random.default_rng(3879)
sin = np.sin
exp = np.exp
tau = np.pi * 2


def add(at, s, vol=0.1, pan=0, wet=0):
    i = round(at * f)
    n = min(len(s), len(audio) - i)
    if n <= 0:
        return
    v = s[:n, None] * np.array([np.sqrt(1 - pan), np.sqrt(1 + pan)]) * vol
    audio[i : i + n] += v
    if wet:
        fx[i : i + n] += v * wet


def time(d):
    return np.arange(int(d * f)) / f


def hz(n):
    return 440 * 2 ** ((n - 69) / 12)


def gate(t, attack, rel):
    return np.minimum(1, t / attack) * np.minimum(1, (t[-1] - t) / rel)


def noise(n, note=5):
    x = rng.normal(0, 1, n)
    return np.convolve(x, np.hanning(note) / np.hanning(note).sum(), mode="same")


def key(at, n, d=0.42, v=0.14, p=0, kind=0):
    t = time(d)
    w = hz(n) * t * tau
    if kind == 0:  # warm bamboo mallet
        s = (
            sin(w + 0.54 * exp(-23 * t) * sin(3.01 * w))
            + 0.32 * sin(w * 2) * exp(-12 * t)
            + 0.41 * sin(w * 4.03) * exp(-26 * t)
            + 0.13 * sin(w * 5.12) * exp(-44 * t)
        ) * exp(-4.8 * t)
        wet = 0.42
    elif kind == 1:
        s = (
            sin(w + 0.12 * sin(t * tau * 5))
            + 0.25 * sin(w * 2.005)
            + 0.19 * sin(w * 3)
            + 0.12 * sin(4.985 * w)
            + 0.08 * sin(w * 7)
        ) * exp(-2.25 * t)
        wet = 0.29
    elif kind == 2:
        s = (
            sin(w)
            + 0.3 * sin(w * 2)
            + 0.15 * sin(w * 3)
            + 0.075 * sin(w * 4)
            + 0.046 * sin(w * 6)
        ) * exp(-1.35 * t)
        wet = 0
    elif kind == 3:
        s = (
            (sin(w) + sin(w * 0.9966) + 0.4 * sin(w * 2.002) + 0.28 * sin(w * 3.006))
            * 0.48
            * (0.78 - 0.18 * np.cos(2 * tau * t))
        )
        add(at, s * gate(t, 0.15, 0.44), v, p, 0.23)
        return
    else:
        s = (
            sin(w)
            + 0.5 * sin(2.71 * w) * exp(-7 * t)
            + 0.22 * sin(4.3 * w) * exp(-19 * t)
        ) * exp(-2.2 * t)
        wet = 0.58
    add(at, s * gate(t, 0.004, min(0.064, d * 0.32)), v, p, wet)


def kick(at, vol=1):
    t = time(0.41)
    s = sin(
        tau * (50 * t + 95 * (1 - exp(-32 * t)) / 32 + 2.6 * (1 - exp(-110 * t)))
    ) * exp(-10 * t) + 0.17 * noise(len(t)) * exp(-242 * t)
    add(at, s * gate(t, 0.001, 0.04), 0.52 * vol)


def hat(at, v=1, op=False, pan=0.16):
    t = time(0.225 if op else 0.086)
    s = noise(len(t), 5)
    s = s - noise(len(t), 14) * 0.12 - np.convolve(s, np.ones(9) / 9, mode="same")
    add(
        at,
        s * exp(-t * (17 if op else 58)) * gate(t, 0.001, 0.018),
        v * 0.104,
        pan,
        0.06,
    )


def snap(at, v=1):
    t = time(0.23)
    sn = noise(len(t), 13)
    sn -= np.convolve(sn, np.ones(33) / 33, mode="same")
    s = (
        0.63 * sin(tau * (174 * t + 0.77 * (1 - exp(-61 * t)))) * exp(-30 * t)
        + sn * exp(-15 * t) * 1.5
    )
    add(at, s * gate(t, 0.002, 0.03), v * 0.26, -0.05, 0.23)
    for i in range(3):
        add(
            at + i * 0.009,
            noise(len(t), 8) * exp(-29 * t),
            0.075 * v,
            i * 0.3 - 0.3,
            0.14,
        )


def block(at, x, v=0.2, p=0):
    t = time(0.19)
    w = tau * x * t
    s = (sin(w) + 0.48 * sin(w * 1.46) + 0.21 * sin(w * 3.07) + noise(len(t), 9)) * exp(
        -48 * t
    )
    add(at, s * gate(t, 0.0005, 0.04), v, p, 0.36)


def sweep(at, d=0.43, v=0.18):
    t = time(d + 0.42)
    env = np.minimum(1, t / d) ** 3 * exp(-np.maximum(0, t - d) * 9)
    for a in [-1, 1]:
        s = noise(len(t), 41) + noise(len(t), 11) * 0.34
        add(at - d, env * s, v, 0.56 * a, 0.51)


def drop(at):
    t = time(1.18)
    add(
        at,
        sin(tau * (38 * t + 25 * (1 - exp(-t * 7)) / 7))
        * exp(-4.2 * t)
        * gate(t, 0.006, 0.1),
        0.45,
    )
    block(at, 208, 0.29)
    block(at + 0.036, 142, 0.2)


chords = {
    "E": (40, [52, 59, 62, 66, 67]),
    "C": (36, [52, 55, 59, 62, 67]),
    "G": (31, [50, 55, 59, 62, 69]),
    "D": (38, [50, 57, 62, 64, 66]),
    "A": (33, [52, 57, 60, 64, 67]),
    "B": (35, [51, 57, 59, 63, 66]),
}
prog = "EDECGDEC GDAECGDE CBECDEGE".replace(" ", "")
mel = [
    [],
    [(2.5, 71, 0.36), (3, 74, 0.36), (3.5, 78, 0.29)],
    [(0, 76, 0.9), (1.5, 71, 0.33), (2, 74, 0.6), (3, 79, 0.58)],
    [(0, 76, 0.72), (1, 74, 0.48), (2, 71, 0.92), (3.5, 67, 0.38)],
    [(0, 67, 0.58), (1, 74, 0.46), (1.75, 71, 0.41), (2.5, 76, 0.61), (3.5, 74, 0.38)],
    [(0, 69, 0.81), (1, 66, 0.42), (2, 69, 0.6), (3, 74, 0.54)],
    [(0, 71, 0.83), (1.5, 76, 0.6), (2.5, 79, 0.45), (3, 78, 0.4)],
    [(0, 76, 0.86), (1.25, 74, 0.4), (2, 72, 0.61), (3, 67, 0.4)],
    [(0, 67, 0.48), (1.5, 71, 0.3), (2, 74, 0.6), (3, 79, 0.45)],
    [(0, 81, 0.58), (1, 79, 0.37), (1.5, 78, 0.39), (2.5, 74, 0.56)],
    [(0, 76, 0.83), (1.5, 72, 0.45), (2, 71, 0.49), (3.25, 69, 0.42)],
    [(0, 67, 0.62), (1, 71, 0.5), (2, 64, 0.8)],
    [(0, 72, 0.4), (1, 76, 0.43), (1.75, 79, 0.26), (2.5, 83, 0.43), (3.25, 79, 0.38)],
    [(0, 74, 0.68), (1, 71, 0.46), (2, 67, 0.63), (3, 74, 0.52)],
    [(0, 69, 0.5), (1, 74, 0.4), (1.5, 76, 0.3), (2, 78, 0.72), (3, 81, 0.4)],
    [(0, 83, 0.76), (1.5, 79, 0.51), (2.25, 78, 0.3), (3, 76, 0.47)],
    [(0, 76, 0.61), (1, 74, 0.48), (2, 72, 0.58), (3, 71, 0.33), (3.5, 69, 0.24)],
    [(0, 66, 0.8), (2, 63, 0.74)],
    [(0, 64, 0.78), (2, 71, 0.55), (3, 74, 0.4)],
    [(0, 76, 0.73), (1.5, 72, 0.63), (3, 67, 0.56)],
    [(0, 69, 0.61), (1.5, 74, 0.4), (2, 78, 0.56), (3, 81, 0.38)],
    [(0, 83, 0.68), (1, 79, 0.5), (1.75, 76, 0.32), (2.5, 74, 0.47), (3, 71, 0.5)],
    [(0, 79, 0.68), (1.5, 74, 0.5), (2.5, 71, 0.49), (3, 74, 0.48)],
    [(0, 76, 1.83)],
]
for i, ch in enumerate(prog):
    a = i * 2
    root, voicing = chords[ch]
    full = 4 <= i < 17 or 20 <= i < 23
    for j, n in enumerate(voicing):
        key(a + j * 0.012, n, 2.23, 0.048 if i > 1 else 0.021, (-1) ** j * 0.43, 3)
    for beat, n, d in mel[i]:
        key(a + 0.5 * beat, n, d, 0.137 if full else 0.145, 0, 1 if full else 0)
        if full:
            key(a + 0.5 * beat + 0.009, n - 12, d, 0.087, 0.08)
    if i == 23:
        for j, n in enumerate([40, 52, 59, 64, 67, 71, 76, 83]):
            key(46 + 0.043 * j, n, 1.8, 0.13 - 0.008 * j, 0.3 * sin(j * 3), 4)
        continue
    pattern = [0, 2, 3, 2, 1, 3, 2, 4, 0, 2, 1, 3, 1, 2, 4, 3]
    for j, k in enumerate(pattern):
        if not full and j % 4:
            continue
        if i < 2 and j == 0:
            continue
        if j % 2 and i not in [6, 7, 10, 11, 13, 14, 15, 16, 20, 21]:
            continue
        key(
            a + 0.125 * j,
            voicing[k] + (12 if i >= 12 else 0),
            0.23,
            0.047 + (0.024 if j % 4 == 0 else 0),
            (-1) ** (j % 3) * 0.34,
            0,
        )
    for beat, step, d in (
        [(0, 0, 0.34), (1.5, 0, 0.22), (2, 12, 0.22), (2.75, 7, 0.19), (3.5, 0, 0.21)]
        if full
        else [(0, 0, 0.94), (2, 7, 0.53)]
    ):
        key(a + beat * 0.5, root + step, d, 0.215 if full else 0.152, 0, 2)
    if full:
        for beat in [0, 1.5, 2, 3.5] if i % 2 else [0, 1.5, 2.75]:
            kick(a + beat * 0.5, 0.87)
        for beat in [1, 3]:
            snap(a + 0.5 * beat, 0.96)
        for j in range(8):
            hat(a + j * 0.25, 0.62 if j % 2 == 0 else 1, j == 7, 0.32 * (-1) ** j)
    elif i > 1:
        kick(a, 0.76)
        snap(a + 1, 0.58)
        for j in [1, 3, 5, 7]:
            hat(a + j * 0.25, 0.56)
    if i in (3, 6, 10, 13, 16, 20):
        for j in range(4):
            snap(a + 1.5 + j * 0.125, 0.26 + j * 0.15)
for i in range(8):
    block(i * 0.5, 740 if i % 2 else 440, 0.27, (-1) ** i * 0.25)
    block(i * 0.5 + 0.25, 1120, 0.095, (-1) ** (i + 1) * 0.3)
for t in [2, 4, 8, 10.2, 14.5, 16.95, 22, 24.5, 29.5, 34, 36.5, 42, 46]:
    sweep(t, 0.34 if t != 42 else 0.86, 0.26)
    if t in [4, 8, 14.5, 22, 24.5, 29.5, 34, 42, 46]:
        drop(t)
for t in [4, 14.5, 22, 24.5, 34.7, 38.1, 39.7, 42]:
    for i, n in enumerate([76, 79, 83]):
        key(t + i * 0.074, n, 0.7, 0.112, 0.22 * i - 0.26, 4)
for t in [10.66, 17.45, 25.1, 29.86]:
    for j in range(3):
        block(t + 0.089 * j, 415 + 125 * j, 0.158, j * 0.31 - 0.29)
for j in range(12):
    key(5.4 + j * 0.132, [83, 86, 88, 91, 88, 86][j % 6], 0.6, 0.035, 0.63 * sin(j), 4)
for k in range(2):
    x = noise(f * length, 129)
    t = time(length)
    add(0, x * (0.32 + 0.4 * sin(t * 3) ** 2), 0.105, k * 1.4 - 0.7)
for delta, v in [
    (0.041, 0.22),
    (0.063, 0.21),
    (0.095, 0.18),
    (0.167, 0.15),
    (0.237, 0.12),
    (0.375, 0.31),
    (0.5625, 0.18),
    (0.75, 0.08),
]:
    pos = int(delta * f)
    audio[pos:] += fx[:-pos, ::-1] * v
for j in range(24):
    d = int(f * rng.uniform(0.014, 0.6))
    audio[d:] += fx[:-d] * 0.045 * exp(-2 * d / f)
t = time(length)
audio *= np.minimum(1, t / 0.03)[:, None] * np.clip((48 - t) / 0.81, 0, 1)[:, None]
audio = np.tanh(audio * 1.32) * 0.91
with wave.open(
    str(Path(os.environ.get("TEASER_OUT", "target/teaser")) / "pulse.wav"), "wb"
) as w:
    w.setnchannels(2)
    w.setsampwidth(2)
    w.setframerate(f)
    w.writeframes((audio * 32767).astype("<i2").tobytes())
