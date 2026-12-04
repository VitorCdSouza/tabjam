#!/usr/bin/env bash
# Installs what the "Original" sound source uses: yt-dlp, which downloads the
# song's audio from YouTube, and the two instrument separators (six parts:
# drums, bass, other, vocals, guitar, piano), Demucs' htdemucs_6s for a quick
# first pass and BS-RoFormer SW (bs-roformer-infer) for a cleaner one, with a
# CPU build of PyTorch, in a virtual environment of its own under
# ~/.local/share/tabjam/demucs, where TabJam looks for it. Run it again to
# update. Remove that folder to uninstall.
#
# Demucs is installed without its declared dependencies: TabJam calls its
# Python API only (tools/separate.py, built into the binary), which needs
# neither torchaudio nor lameenc, and those do not always have a build for the
# newest Python.
set -euo pipefail

data=${XDG_DATA_HOME:-$HOME/.local/share}
venv=$data/tabjam/demucs
python=${PYTHON:-python3}

"$python" -m venv "$venv"
pip=("$venv/bin/python" -m pip install --quiet --upgrade)
"${pip[@]}" pip
"${pip[@]}" torch --index-url https://download.pytorch.org/whl/cpu
"${pip[@]}" numpy einops julius pyyaml tqdm dora-search
"${pip[@]}" --no-deps demucs openunmix
"${pip[@]}" yt-dlp bs-roformer-infer

# the models' weights come down on the first separation; fetching them here
# makes that one as quick as the rest. BS-RoFormer's (about 700 MB) go to
# ~/.cache/bs-roformer-infer.
"$venv/bin/python" -c "from demucs.pretrained import get_model; get_model('htdemucs_6s')"
"$venv/bin/python" -c "from bs_roformer.download import ensure_model_assets; ensure_model_assets('roformer-model-bs-roformer-sw-by-jarredou')"
echo "Separators installed in $venv"
