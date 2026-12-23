//! The TFLite graph run naively, in its own NHWC layout, straight from TFLite's op
//! definitions: slow, but independent of `onnx.rs`'s transposes, weight permutations and
//! padding, so comparing the two checks the conversion. It shares only the reading of
//! the file (`tflite.rs`).

use super::tflite::{Activation, Kind, Model, Padding, R, same_pads};

/// A 4-D NHWC tensor.
#[derive(Clone)]
pub(crate) struct T4 {
    pub(crate) shape: [usize; 4],
    pub(crate) data: Vec<f32>,
}

impl T4 {
    fn zeros(shape: [usize; 4]) -> Self {
        Self {
            shape,
            data: vec![0.0; shape.iter().product()],
        }
    }
    fn at(&self, n: usize, y: usize, x: usize, c: usize) -> f32 {
        let [_, h, w, ch] = self.shape;
        self.data[((n * h + y) * w + x) * ch + c]
    }
}

fn act(v: f32, a: Activation) -> f32 {
    match a {
        Activation::None => v,
        Activation::Relu => v.max(0.0),
        Activation::Relu6 => v.clamp(0.0, 6.0),
    }
}

fn shape4(s: &[usize]) -> R<[usize; 4]> {
    s.try_into()
        .map_err(|_| format!("expected 4 dims, got {s:?}"))
}

/// Runs the model on `input` (NHWC, the input tensor's shape); returns the output.
pub(crate) fn run(m: &Model, input: &[f32]) -> R<T4> {
    let mut values: Vec<Option<T4>> = vec![None; m.tensors.len()];
    let input_t = m.inputs[0];
    values[input_t] = Some(T4 {
        shape: shape4(&m.tensors[input_t].shape)?,
        data: input.to_vec(),
    });
    for op in &m.ops {
        let x = values[op.inputs[0]].clone().ok_or("input not computed")?;
        let out_shape = shape4(&m.tensors[op.outputs[0]].shape)?;
        let mut out = T4::zeros(out_shape);
        let [_, oh, ow, oc] = out_shape;
        let [_, ih, iw, ic] = x.shape;
        match &op.kind {
            Kind::Conv {
                padding,
                stride,
                dilation,
                act: a,
            }
            | Kind::Depthwise {
                padding,
                stride,
                dilation,
                act: a,
                ..
            } => {
                let depthwise = matches!(op.kind, Kind::Depthwise { .. });
                let multiplier = if let Kind::Depthwise { multiplier, .. } = op.kind {
                    multiplier
                } else {
                    1
                };
                let w = m.f32s(op.inputs[1])?;
                let b = m.f32s(op.inputs[2])?;
                let ws = shape4(&m.tensors[op.inputs[1]].shape)?;
                let (kh, kw) = (ws[1], ws[2]);
                let (pt, pl) = match padding {
                    Padding::Valid => (0, 0),
                    Padding::Same => (
                        same_pads(ih, kh, stride[0], dilation[0]).0,
                        same_pads(iw, kw, stride[1], dilation[1]).0,
                    ),
                };
                for y in 0..oh {
                    for xx in 0..ow {
                        for o in 0..oc {
                            let mut sum = b[o];
                            for ky in 0..kh {
                                let iy = (y * stride[0] + ky * dilation[0]) as isize - pt as isize;
                                if iy < 0 || iy >= ih as isize {
                                    continue;
                                }
                                for kx in 0..kw {
                                    let ix =
                                        (xx * stride[1] + kx * dilation[1]) as isize - pl as isize;
                                    if ix < 0 || ix >= iw as isize {
                                        continue;
                                    }
                                    let (iy, ix) = (iy as usize, ix as usize);
                                    if depthwise {
                                        // Filter [1, kh, kw, C·m]; output channel o reads input o / m.
                                        sum += x.at(0, iy, ix, o / multiplier)
                                            * w[(ky * kw + kx) * oc + o];
                                    } else {
                                        // Filter [O, kh, kw, I].
                                        for c in 0..ic {
                                            sum += x.at(0, iy, ix, c)
                                                * w[((o * kh + ky) * kw + kx) * ic + c];
                                        }
                                    }
                                }
                            }
                            out.data[(y * ow + xx) * oc + o] = act(sum, *a);
                        }
                    }
                }
            }
            Kind::TransposeConvBias { padding, stride } => {
                let w = m.f32s(op.inputs[1])?;
                let b = m.f32s(op.inputs[2])?;
                let ws = shape4(&m.tensors[op.inputs[1]].shape)?;
                let (kh, kw) = (ws[1], ws[2]);
                let (pt, pl) = match padding {
                    Padding::Valid => (0, 0),
                    Padding::Same => (
                        same_pads(oh, kh, stride[0], 1).0,
                        same_pads(ow, kw, stride[1], 1).0,
                    ),
                };
                // Scatter: input (iy, ix) adds into output (iy·s + ky − pad, ix·s + kx − pad).
                for iy in 0..ih {
                    for ix in 0..iw {
                        for ky in 0..kh {
                            let y = (iy * stride[0] + ky) as isize - pt as isize;
                            if y < 0 || y >= oh as isize {
                                continue;
                            }
                            for kx in 0..kw {
                                let xx = (ix * stride[1] + kx) as isize - pl as isize;
                                if xx < 0 || xx >= ow as isize {
                                    continue;
                                }
                                for o in 0..oc {
                                    let mut sum = 0.0;
                                    for c in 0..ic {
                                        sum += x.at(0, iy, ix, c)
                                            * w[((o * kh + ky) * kw + kx) * ic + c];
                                    }
                                    out.data[(y as usize * ow + xx as usize) * oc + o] += sum;
                                }
                            }
                        }
                    }
                }
                for (i, v) in out.data.iter_mut().enumerate() {
                    *v += b[i % oc];
                }
            }
            Kind::Add { act: a } | Kind::Mul { act: a } => {
                let yv = values[op.inputs[1]].clone().ok_or("input not computed")?;
                let add = matches!(op.kind, Kind::Add { .. });
                let pick = |t: &T4, y: usize, xx: usize, c: usize| {
                    let [_, h, w, ch] = t.shape;
                    t.at(
                        0,
                        if h == 1 { 0 } else { y },
                        if w == 1 { 0 } else { xx },
                        if ch == 1 { 0 } else { c },
                    )
                };
                for y in 0..oh {
                    for xx in 0..ow {
                        for c in 0..oc {
                            let (p, q) = (pick(&x, y, xx, c), pick(&yv, y, xx, c));
                            out.data[(y * ow + xx) * oc + c] =
                                act(if add { p + q } else { p * q }, *a);
                        }
                    }
                }
            }
            Kind::Mean { .. } => {
                let axes = m.i32s(op.inputs[1])?;
                if axes != [1, 2] {
                    return Err(format!("MEAN over {axes:?}"));
                }
                for (c, mean) in out.data.iter_mut().enumerate().take(ic) {
                    let mut sum = 0.0;
                    for y in 0..ih {
                        for xx in 0..iw {
                            sum += x.at(0, y, xx, c);
                        }
                    }
                    *mean = sum / (ih * iw) as f32;
                }
            }
            Kind::ResizeBilinear {
                align_corners,
                half_pixel,
            } => {
                // TF's resize_bilinear, including its clamping at the edges.
                let scale = |i: usize, o: usize| {
                    if *align_corners && o > 1 {
                        (i - 1) as f32 / (o - 1) as f32
                    } else {
                        i as f32 / o as f32
                    }
                };
                let (sy, sx) = (scale(ih, oh), scale(iw, ow));
                let src = |o: usize, s: f32| {
                    if *half_pixel {
                        (o as f32 + 0.5) * s - 0.5
                    } else {
                        o as f32 * s
                    }
                };
                let taps = |v: f32, n: usize| {
                    let lo = v.floor();
                    let frac = v - lo;
                    let l = (lo.max(0.0) as usize).min(n - 1);
                    let h = (v.ceil().max(0.0) as usize).min(n - 1);
                    (l, h, frac)
                };
                for y in 0..oh {
                    let (y0, y1, fy) = taps(src(y, sy), ih);
                    for xx in 0..ow {
                        let (x0, x1, fx) = taps(src(xx, sx), iw);
                        for c in 0..oc {
                            let top =
                                x.at(0, y0, x0, c) + (x.at(0, y0, x1, c) - x.at(0, y0, x0, c)) * fx;
                            let bottom =
                                x.at(0, y1, x0, c) + (x.at(0, y1, x1, c) - x.at(0, y1, x0, c)) * fx;
                            out.data[(y * ow + xx) * oc + c] = top + (bottom - top) * fy;
                        }
                    }
                }
            }
            Kind::HardSwish => {
                for (o, &v) in out.data.iter_mut().zip(&x.data) {
                    *o = v * (v + 3.0).clamp(0.0, 6.0) / 6.0;
                }
            }
            Kind::Relu => {
                for (o, &v) in out.data.iter_mut().zip(&x.data) {
                    *o = v.max(0.0);
                }
            }
            Kind::Logistic => {
                for (o, &v) in out.data.iter_mut().zip(&x.data) {
                    *o = 1.0 / (1.0 + (-v).exp());
                }
            }
        }
        values[op.outputs[0]] = Some(out);
    }
    values[m.outputs[0]]
        .take()
        .ok_or_else(|| "output not computed".into())
}
