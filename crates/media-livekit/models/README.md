# Models

## DeepFilterNet3

`DeepFilterNet3_onnx.tar.gz`: the DeepFilterNet3 model (encoder, ERB decoder and DF
decoder as ONNX, with its `config.ini`), byte for byte as in the DeepFilterNet
repository at tag v0.5.6 (`models/DeepFilterNet3_onnx.tar.gz`, 7,983,136 bytes).

- Source: https://github.com/Rikorose/DeepFilterNet (Schröter et al., Interspeech 2023).
- Licence: MIT OR Apache-2.0. The repository's README: "DeepFilterNet is free and open
  source! All code in this repository is dual-licensed ... This applies to all code and
  model weights." Texts: `third_party/deep_filter/LICENSE-MIT`, `LICENSE-APACHE`.
- SHA-256 `c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616`, checked by
  `src/noise/dfn3.rs`'s tests. Compiled into the app with `include_bytes!`.

## MediaPipe Selfie Segmenter (landscape)

`selfie_segmenter_landscape.tflite`: the camera's person segmenter (blur and backgrounds,
src/camera/effects/), byte for byte as Google published it (250,177 bytes, float16).

- Source: https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter_landscape/float16/latest/selfie_segmenter_landscape.tflite
  (model card: https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Landscape).
- Licence: Apache-2.0, per its model card.
- SHA-256 `490e9ea734313e0de10fa0cd9e3c6133e36ea4db2b7a49bde9ef019f72796b8e`, checked by
  `src/camera/effects/model/mod.rs`'s tests. Compiled into the app with `include_bytes!`,
  converted to ONNX in memory at load by our own code (no conversion tool; see
  docs/research/camera-effects.md).
