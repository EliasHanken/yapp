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

# Test videos

`videos/halves.mp4`: one second made with ffmpeg, 192 by 128 at 30 pictures a second, H.264
and AAC. Red for half a second and then blue, silent and then a tone of 440 Hz from the same
moment on. `videos/turned.mov` is the same, said to be shown a quarter turned.
`videos/lead-in.mov` is the same again, its sound from Apple's encoder, which begins it with
2,112 samples that aren't to be heard.
`videos/corners.mov`: half a second without sound, red, green, blue and white in its corners
(from left to right, the topmost first) once it's turned as it says.
`videos/trimmed.mp4`: 60 pictures a second without sound, 1.5 s red and then 1.5 s blue, of
which the first 1.25 s were cut off without encoding it again (`-ss 1.25 -c copy`): they're in
the file still.
`videos/full-colour.mp4` and `videos/half-colour.mp4`: a few red pictures, in H.264 with a colour for every pixel
(4:4:4) and in HEVC with one for every two (4:2:2, 10 bits). Windows decodes neither.
`videos/hdr.mov`: a few pictures in HDR (HEVC, HLG), grey on the left and red on the right. Nobody is in them and no
camera was involved.
