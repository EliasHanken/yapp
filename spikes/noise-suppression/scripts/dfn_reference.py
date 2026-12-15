"""DeepFilterNet3 through its own Python package (PyTorch), offline: the reference the
Rust/tract port is checked against. Not a candidate for the app.

Usage: python dfn_reference.py <in_dir> <out_dir>
Needs: deepfilternet==0.5.6, torch==2.1.2, torchaudio==2.1.2, numpy<2, soundfile.
init_df() downloads the DeepFilterNet3 checkpoint (MIT OR Apache-2.0) on first use.
"""

import os
import sys

import soundfile as sf
import torch
from df.enhance import enhance, init_df


def main():
    src, dst = sys.argv[1], sys.argv[2]
    os.makedirs(dst, exist_ok=True)
    model, state, _ = init_df()  # DeepFilterNet3, no post-filter
    for name in sorted(f for f in os.listdir(src) if f.endswith(".wav")):
        audio, rate = sf.read(os.path.join(src, name), dtype="float32")
        assert rate == state.sr()
        out = enhance(model, state, torch.from_numpy(audio)[None])  # delay compensated
        sf.write(os.path.join(dst, name), out[0].numpy(), rate, subtype="PCM_16")


if __name__ == "__main__":
    main()
