# Test audio

`keyboard-noisy.wav` and `keyboard-clean.wav`: 48 kHz mono 16-bit, 3.02 s. Clip
`keyboard_p232_065` of the noise suppression spike's mix set
(`spikes/noise-suppression/scripts/prepare.py` on branch `research/noise-suppression`):
1.0 s of keyboard noise alone, then speech with the noise under it at 5 dB SNR, then
0.5 s of noise alone. `keyboard-clean.wav` is the same speech without noise (silence
where the other has noise alone).

- Speech: VoiceBank-DEMAND clean test set, speaker p232, sentence 065
  (Valentini-Botinhao, 2017, University of Edinburgh, doi:10.7488/ds/2117). CC BY 4.0.
- Noise: MS-SNSD `Typing` clips (Microsoft, https://github.com/microsoft/MS-SNSD), from
  Freesound, CC0 per MS-SNSD's README.
