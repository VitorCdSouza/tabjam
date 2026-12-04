"""Separates a recording into six parts for TabJam's "Original" sound source.

usage: python separate.py <audio file> <output folder> [fast|fine]

Writes one file per part into the folder: drums, bass, other, vocals, guitar, piano, each `<name>.pcm` with
interleaved 16-bit little-endian stereo samples at 44.1 kHz and no header, and `done` last, so a folder without it is
an interrupted run. Prints `PROGRESS <percent>` lines on stdout while it works.

Two models, run one after the other the first time a file is read:

- fast (the default): Demucs' htdemucs_6s, about 0.7 s per second of music on 28 threads. Its guitar and bass leak
  into each other some.
- fine: jarredou's BS-RoFormer SW (six stems, CC-BY-NC-SA 4.0), through the bs-roformer-infer package, much cleaner
  between guitar and bass but about 3 s per second of music on this CPU (AVX2, no bfloat16). Its weights (about
  700 MB) are fetched into ~/.cache/bs-roformer-infer on first use if tools/install-demucs.sh has not fetched them.

TabJam carries this file in its binary and runs it with the Python of the environment tools/install-demucs.sh makes.
It needs ffmpeg on the PATH to read the file.
"""

import os
import subprocess
import sys

import types

import numpy as np
import torch

FINE_MODEL = "roformer-model-bs-roformer-sw-by-jarredou"
RATE = 44100


def progress(percent):
    print(f"PROGRESS {percent}", flush=True)


def tracked(iterable, **_):
    # the chunks Demucs applies its model to, as its own tqdm would show them.
    items = list(iterable)
    for i, item in enumerate(items):
        yield item
        progress(min(99, 5 + int(94 * (i + 1) / max(1, len(items)))))


def separate_fast(wav):
    """The parts with Demucs' htdemucs_6s, by name."""
    import demucs.apply
    from demucs.apply import apply_model
    from demucs.pretrained import get_model

    model = get_model("htdemucs_6s")
    model.eval()
    ref = wav.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    demucs.apply.tqdm = types.SimpleNamespace(tqdm=tracked)
    with torch.no_grad():
        parts = apply_model(model, ((wav - mean) / std)[None], device="cpu", split=True, overlap=0.25, progress=True)[0]
    parts = parts * std + mean
    return dict(zip(model.sources, parts))


def load_fine_model():
    import yaml
    from bs_roformer.download import ensure_model_assets
    from bs_roformer.inference import SafeLoaderWithTuple
    from bs_roformer.utils import get_model_from_config
    from ml_collections import ConfigDict

    weights, config_path = ensure_model_assets(FINE_MODEL)
    with open(config_path) as f:
        config = ConfigDict(yaml.load(f, Loader=SafeLoaderWithTuple))
    model = get_model_from_config("bs_roformer", config)
    model.load_state_dict(torch.load(weights, map_location="cpu"))
    model.eval()
    return model, config


def separate_fine(mix):
    """The parts of `mix` (2 × samples) with BS-RoFormer SW, by name: chunk by chunk as bs-roformer-infer's demix_track
    does, but overlapped only by the crossfade (a fifth of a chunk, not half), which takes 40% less time."""
    model, config = load_fine_model()
    size = config.inference.chunk_size
    fade = size // 10
    step = size - 2 * fade
    border = size - step
    length = mix.shape[1]
    padded = length > 2 * border
    if padded:
        mix = torch.nn.functional.pad(mix[None], (border, border), mode="reflect")[0]
    total = mix.shape[1]
    window = torch.ones(size)
    window[:fade] = torch.linspace(0, 1, fade)
    window[-fade:] = torch.linspace(1, 0, fade)
    parts = len(config.training.instruments)
    result = torch.zeros((parts, 2, total))
    weight = torch.zeros(total)
    starts = list(range(0, total, step))
    with torch.inference_mode():
        for n, i in enumerate(starts):
            part = mix[:, i : i + size]
            got = part.shape[1]
            if got < size:
                mode = "reflect" if got > size // 2 + 1 else "constant"
                part = torch.nn.functional.pad(part[None], (0, size - got), mode=mode)[0]
            out = model(part[None])[0]
            w = window.clone()
            if i == 0:
                w[:fade] = 1
            if i + size >= total:
                w[-fade:] = 1
            result[..., i : i + got] += out[..., :got] * w[:got]
            weight[i : i + got] += w[:got]
            progress(min(99, 5 + int(94 * (n + 1) / len(starts))))
    result /= weight.clamp(min=1e-8)
    if padded:
        result = result[..., border:-border]
    return dict(zip(config.training.instruments, result[..., :length]))


def main():
    src, out = sys.argv[1], sys.argv[2]
    fine = len(sys.argv) > 3 and sys.argv[3] == "fine"
    os.makedirs(out, exist_ok=True)
    # BS-RoFormer runs no faster on the hyperthreads than on the cores alone, and leaves them to the rest.
    cpus = os.cpu_count() or 4
    torch.set_num_threads(max(1, cpus // 2) if fine else cpus)
    progress(0)
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-nostdin", "-i", src, "-f", "f32le", "-ac", "2", "-ar", str(RATE), "-"],
        capture_output=True,
        check=True,
    ).stdout
    wav = torch.from_numpy(np.frombuffer(raw, dtype=np.float32).copy()).view(-1, 2).t().contiguous()
    progress(5)
    parts = separate_fine(wav) if fine else separate_fast(wav)
    for name, part in parts.items():
        pcm = (part.clamp(-1, 1).t().numpy() * 32767).astype("<i2")
        tmp = os.path.join(out, name + ".pcm.tmp")
        pcm.tofile(tmp)
        os.replace(tmp, os.path.join(out, name + ".pcm"))
    open(os.path.join(out, "done"), "w").close()
    progress(100)


if __name__ == "__main__":
    main()
