//! The person segmenter: Google's MediaPipe Selfie Segmenter (landscape), as published
//! (models/README.md), compiled in. Read by our own TFLite reader ([`tflite`]), written
//! as ONNX in memory ([`onnx`]) and run on `tract-onnx`, the tract DeepFilterNet3 runs
//! on: no conversion tool, no new runtime (docs/research/camera-effects.md, route B′).
//!
//! It takes 256×144 RGB in 0..1 and says, per pixel, how likely it is to be a person.
//! Setting it up takes about 40 ms; a mask about 18 ms on the reference Mac, so it runs
//! on a thread of its own ([`super::masks`]).

pub(crate) mod onnx;
#[cfg(test)]
mod reference;
pub(crate) mod tflite;

use tract_onnx::prelude::*;

use super::compositor::model_input;
use super::frame::I420;
use super::masks::{Of, Outline, Segmenter};
use onnx::Reader;

/// The model as Google published it.
pub(crate) static MODEL: &[u8] =
    include_bytes!("../../../../models/selfie_segmenter_landscape.tflite");

/// The model's input and output size.
pub(crate) const MASK_W: usize = 256;
pub(crate) const MASK_H: usize = 144;

type Plan = TypedSimplePlan<TypedModel>;

/// The model, set up and ready to run.
pub(crate) struct Selfie {
    plan: Plan,
    /// The frame as the model takes it.
    input: Vec<f32>,
}

impl Selfie {
    /// Reads, converts and optimises the compiled-in model: not on a capture thread.
    pub(crate) fn load() -> Result<Self, String> {
        let model = tflite::parse(MODEL).map_err(|e| format!("reading the model: {e}"))?;
        let plan = plan(&model, [1, MASK_H, MASK_W, 3])?;
        let input = vec![0.0; MASK_W * MASK_H * 3];
        Ok(Selfie { plan, input })
    }

    /// The person in `frame`.
    pub(crate) fn find(&mut self, frame: &I420) -> Result<Outline, String> {
        model_input(frame, &mut self.input);
        outline(&run(&self.plan, [1, MASK_H, MASK_W, 3], &self.input)?)
    }
}

/// The outline in what the model gave: for each pixel how likely it is a person, 0..=1.
pub(super) fn outline(out: &[f32]) -> Result<Outline, String> {
    if out.len() != MASK_W * MASK_H {
        return Err(format!("a mask of {} values", out.len()));
    }
    let person = |p: &f32| (p.clamp(0.0, 1.0) * 255.0).round() as u8;
    let pixels = out.iter().map(person).collect();
    Ok(Outline::new(MASK_W, MASK_H, pixels))
}

/// `model` converted and set up for tract, with its input of `shape` (NHWC).
fn plan(model: &tflite::Model, shape: [usize; 4]) -> Result<Plan, String> {
    let onnx =
        onnx::convert(model, Reader::Tract).map_err(|e| format!("converting the model: {e}"))?;
    tract_onnx::onnx()
        .model_for_read(&mut &onnx[..])
        .and_then(|m| m.with_input_fact(0, f32::fact(shape).into()))
        .and_then(|m| m.into_optimized())
        .and_then(|m| m.into_runnable())
        .map_err(|e| format!("setting the model up: {e}"))
}

/// Runs `plan` on `input` (NHWC, `shape`): its one output, flat.
fn run(plan: &Plan, shape: [usize; 4], input: &[f32]) -> Result<Vec<f32>, String> {
    let tensor = Tensor::from_shape(&shape, input).map_err(|e| e.to_string())?;
    let out = plan
        .run(tvec!(tensor.into()))
        .map_err(|e| format!("running the model: {e}"))?;
    let view = out
        .first()
        .ok_or("the model gave nothing")?
        .to_array_view::<f32>()
        .map_err(|e| e.to_string())?;
    Ok(view.iter().copied().collect())
}

impl Segmenter for Selfie {
    fn segment(&mut self, frame: &I420, _: Of) -> Result<Outline, String> {
        self.find(frame)
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::tflite::{Activation, Data, Kind, Model, Op, Padding, Tensor};
    use super::*;

    #[test]
    fn the_compiled_in_model_is_the_published_one() {
        let digest = Sha256::digest(MODEL);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex, "490e9ea734313e0de10fa0cd9e3c6133e36ea4db2b7a49bde9ef019f72796b8e",
            "models/README.md says where it's from"
        );
    }

    /// Small numbers that look random and are the same every run.
    fn values(n: usize, seed: u32) -> Vec<f32> {
        let mut state = seed.wrapping_mul(2_654_435_761) | 1;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state % 2001) as f32 / 1000.0 - 1.0
            })
            .collect()
    }

    /// A model of every kind of operation the selfie segmenter uses, on a 6×8 picture:
    /// small enough for the naive interpreter in a debug build.
    fn small_model() -> Model {
        let mut tensors = Vec::new();
        let mut tensor = |name: &str, shape: &[usize], data: Option<Data>| {
            tensors.push(Tensor {
                name: name.into(),
                shape: shape.to_vec(),
                data,
            });
            tensors.len() - 1
        };
        let f = |n: usize, seed: u32| Some(Data::F32(values(n, seed)));
        let input = tensor("input", &[1, 6, 8, 3], None);
        let conv_w = tensor("conv_w", &[4, 3, 3, 3], f(108, 1));
        let conv_b = tensor("conv_b", &[4], f(4, 2));
        let conv = tensor("conv", &[1, 3, 4, 4], None);
        let dw_w = tensor("dw_w", &[1, 3, 3, 4], f(36, 3));
        let dw_b = tensor("dw_b", &[4], f(4, 4));
        let dw = tensor("dw", &[1, 3, 4, 4], None);
        let swish = tensor("swish", &[1, 3, 4, 4], None);
        let axes = tensor("axes", &[2], Some(Data::I32(vec![1, 2])));
        let mean = tensor("mean", &[1, 1, 1, 4], None);
        let gate = tensor("gate", &[1, 1, 1, 4], None);
        let gated = tensor("gated", &[1, 3, 4, 4], None);
        let sum = tensor("sum", &[1, 3, 4, 4], None);
        let size = tensor("size", &[2], Some(Data::I32(vec![6, 8])));
        let big = tensor("big", &[1, 6, 8, 4], None);
        let relu = tensor("relu", &[1, 6, 8, 4], None);
        let up_w = tensor("up_w", &[1, 2, 2, 4], f(16, 5));
        let up_b = tensor("up_b", &[1], f(1, 6));
        let up = tensor("up", &[1, 12, 16, 1], None);
        let out = tensor("out", &[1, 12, 16, 1], None);
        let op = |kind, inputs: &[usize], output: usize| Op {
            kind,
            inputs: inputs.to_vec(),
            outputs: vec![output],
        };
        let ops = vec![
            op(
                Kind::Conv {
                    padding: Padding::Same,
                    stride: [2, 2],
                    dilation: [1, 1],
                    act: Activation::Relu,
                },
                &[input, conv_w, conv_b],
                conv,
            ),
            op(
                Kind::Depthwise {
                    padding: Padding::Same,
                    stride: [1, 1],
                    dilation: [1, 1],
                    multiplier: 1,
                    act: Activation::Relu6,
                },
                &[conv, dw_w, dw_b],
                dw,
            ),
            op(Kind::HardSwish, &[dw], swish),
            op(Kind::Mean { keep_dims: true }, &[swish, axes], mean),
            op(Kind::Logistic, &[mean], gate),
            op(
                Kind::Mul {
                    act: Activation::None,
                },
                &[swish, gate],
                gated,
            ),
            op(
                Kind::Add {
                    act: Activation::None,
                },
                &[gated, dw],
                sum,
            ),
            op(
                Kind::ResizeBilinear {
                    align_corners: false,
                    half_pixel: true,
                },
                &[sum, size],
                big,
            ),
            op(Kind::Relu, &[big], relu),
            op(
                Kind::TransposeConvBias {
                    padding: Padding::Same,
                    stride: [2, 2],
                },
                &[relu, up_w, up_b],
                up,
            ),
            op(Kind::Logistic, &[up], out),
        ];
        Model {
            tensors,
            ops,
            inputs: vec![input],
            outputs: vec![out],
        }
    }

    /// The converter (transposes, permuted weights, padding, the 2× resize written so
    /// that tract 0.22 doesn't extrapolate at its edges) gives what TFLite's own op
    /// definitions do, run naively in TFLite's layout.
    #[test]
    fn the_converted_model_agrees_with_the_reference_interpreter() {
        let model = small_model();
        let shape = [1, 6, 8, 3];
        let input: Vec<f32> = values(6 * 8 * 3, 7).iter().map(|v| v.abs()).collect();
        let got = run(&plan(&model, shape).unwrap(), shape, &input).unwrap();
        let want = reference::run(&model, &input).unwrap().data;
        assert_eq!(got.len(), want.len());
        let worst = got
            .iter()
            .zip(&want)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1e-5, "differ by up to {worst}");
    }

    /// The published model reads, converts and runs: one mask of the right size from a black
    /// picture.
    #[test]
    fn the_published_model_loads_and_makes_a_mask() {
        let mut selfie = Selfie::load().unwrap();
        let mask = selfie.find(&I420::new(320, 176)).unwrap();
        assert_eq!((mask.w, mask.h), (MASK_W, MASK_H));
        let none = mask.pixels.iter().all(|&m| m < 128);
        assert!(none, "no person in a black picture");
    }
}
