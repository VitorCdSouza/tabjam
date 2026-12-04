"""Separates a recording into six parts with Demucs (htdemucs_6s) for TabJam's "Original" sound source.

usage: python separate.py <audio file> <output folder>

Writes one file per part into the folder: drums, bass, other, vocals, guitar, piano, each `<name>.pcm` with
interleaved 16-bit little-endian stereo samples at 44.1 kHz and no header, and `done` last, so a folder without it is
an interrupted run. Prints `PROGRESS <percent>` lines on stdout while it works.

TabJam carries this file in its binary and runs it with the Python of the environment tools/install-demucs.sh makes.
It needs ffmpeg on the PATH to read the file, as Demucs itself does.
"""

import os
import subprocess
import sys
import types

import numpy as np
import torch

import demucs.apply
from demucs.apply import apply_model
from demucs.pretrained import get_model

RATE = 44100


def progress(percent):
    print(f"PROGRESS {percent}", flush=True)


def tracked(iterable, **_):
    # the chunks the model is applied to, as Demucs' own tqdm would show them.
    items = list(iterable)
    for i, item in enumerate(items):
        yield item
        progress(min(99, 5 + int(94 * (i + 1) / max(1, len(items)))))


def main():
    src, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    torch.set_num_threads(os.cpu_count() or 4)
    progress(0)
    model = get_model("htdemucs_6s")
    model.eval()
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-nostdin", "-i", src, "-f", "f32le", "-ac", "2", "-ar", str(model.samplerate), "-"],
        capture_output=True,
        check=True,
    ).stdout
    wav = torch.from_numpy(np.frombuffer(raw, dtype=np.float32).copy()).view(-1, 2).t()
    progress(5)
    ref = wav.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    demucs.apply.tqdm = types.SimpleNamespace(tqdm=tracked)
    with torch.no_grad():
        parts = apply_model(model, ((wav - mean) / std)[None], device="cpu", split=True, overlap=0.25, progress=True)[0]
    parts = parts * std + mean
    for name, part in zip(model.sources, parts):
        pcm = (part.clamp(-1, 1).t().numpy() * 32767).astype("<i2")
        tmp = os.path.join(out, name + ".pcm.tmp")
        pcm.tofile(tmp)
        os.replace(tmp, os.path.join(out, name + ".pcm"))
    open(os.path.join(out, "done"), "w").close()
    progress(100)


if __name__ == "__main__":
    main()
