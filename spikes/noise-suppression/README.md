# ML noise suppression spike

Findings: [docs/research/noise-suppression.md](../../docs/research/noise-suppression.md).

Its own Cargo workspace, outside the main one: check.sh and CI never build it. Nothing
here opens a microphone or plays audio; everything runs on WAV files.

## What's here

- `src/lib.rs`: the candidates behind one `Suppressor` trait, fed 10 ms frames of 48 kHz
  mono: `webrtc-ns` (the APM noise suppressor YAPP runs today), `rnnoise` (nnnoiseless),
  `dfn3` (DeepFilterNet3 through tract), `dfn3-12db` / `dfn3-24db` (the same with an
  attenuation limit), `dfn3-skip` (libDF's per-frame stage skipping, kept to show why
  it's off).
- `src/bin/ns.rs`: `ns process` runs a candidate over a folder and prints per-frame
  timing; `ns pipeline` runs APM echo cancellation, then a candidate, then APM gain
  control, the chain proposed for the app.
- `scripts/prepare.py`: builds the test sets; `scripts/evaluate.py` and
  `scripts/echo_eval.py` score them (PESQ, STOI, SI-SDR, noise and echo removed);
  `scripts/run_all.sh` does all of it; `scripts/dfn_reference.py` runs DeepFilterNet's
  own Python as the reference.

## Run it

```sh
# 1. Data, outside the repo (about 330 MB): VoiceBank-DEMAND test set (CC BY 4.0) and
#    MS-SNSD noise clips (Freesound CC0, DEMAND CC BY-SA 3.0). See the findings doc.
D=~/.cache/yapp/noise-suppression
mkdir -p $D/download/mssnsd && cd $D/download
for f in clean_testset_wav.zip:dec213d3-bf57-4777-9663-c24bdce92d5e \
         noisy_testset_wav.zip:13c1bfbf-14a6-41db-9b41-8f7310f01ad5 \
         logfiles.zip:11185dc8-9cf1-405b-b858-35bd6a04aedd; do
  curl -fL -o "${f%%:*}" "https://datashare.ed.ac.uk/server/api/core/bitstreams/${f#*:}/content"
done
for f in noise_test/Typing_1 noise_test/Typing_2 noise_train/Typing_3 noise_test/Babble_1 \
         noise_test/Babble_2 noise_test/AirConditioner_1 noise_test/AirConditioner_2 \
         noise_train/Traffic_1 noise_train/Square_1; do
  curl -fL -o "mssnsd/$(basename $f).wav" "https://raw.githubusercontent.com/microsoft/MS-SNSD/master/$f.wav"
done
mkdir -p $D/vbd && cd $D/vbd && for z in ../download/*.zip; do unzip -qo "$z"; done

# 2. Python for the metrics (any venv): numpy scipy soundfile pesq pystoi
python -I scripts/prepare.py $D

# 3. Build (the `apm` feature links LiveKit's libwebrtc: run scripts/libwebrtc.sh first)
LK_CUSTOM_WEBRTC=<repo>/.libwebrtc/webrtc-a6e4448 cargo build --release

# 4. Everything: processed clips in $D/out/<set>/<candidate>/, tables in $D/out/*.md
scripts/run_all.sh $D <python>
```
