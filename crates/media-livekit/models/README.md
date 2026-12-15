# DeepFilterNet3 model

`DeepFilterNet3_onnx.tar.gz`: the DeepFilterNet3 model (encoder, ERB decoder and DF
decoder as ONNX, with its `config.ini`), byte for byte as in the DeepFilterNet
repository at tag v0.5.6 (`models/DeepFilterNet3_onnx.tar.gz`, 7,983,136 bytes).

- Source: https://github.com/Rikorose/DeepFilterNet (Schröter et al., Interspeech 2023).
- Licence: MIT OR Apache-2.0. The repository's README: "DeepFilterNet is free and open
  source! All code in this repository is dual-licensed ... This applies to all code and
  model weights." Texts: `third_party/deep_filter/LICENSE-MIT`, `LICENSE-APACHE`.
- SHA-256 `c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616`, checked by
  `src/noise/dfn3.rs`'s tests. Compiled into the app with `include_bytes!`.
