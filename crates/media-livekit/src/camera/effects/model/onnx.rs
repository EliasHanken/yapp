//! The TFLite model ([`super::tflite::Model`]) written as an ONNX graph for `tract-onnx`
//! (and for Windows' own Windows ML, [`Reader`]), by hand: no conversion tool, no new crate. Route B of the camera plan done in our own
//! code, at load time, from the bytes Google published (docs/research/camera-effects.md).
//!
//! TFLite is NHWC; ONNX convolutions are NCHW. Every activation tensor is kept NCHW here
//! (one transpose after the input, one before the output) and weights are permuted:
//! - CONV_2D `[O,H,W,I]` → Conv `[O,I,H,W]`;
//! - DEPTHWISE_CONV_2D `[1,H,W,C·m]` → Conv `[C·m,1,H,W]`, `group = C`;
//! - MediaPipe's `Convolution2DTransposeBias` `[O,H,W,I]` → ConvTranspose `[I,O,H,W]`.
//!
//! Protobuf is written by hand for the handful of ONNX messages needed (onnx.proto field
//! numbers in the comments).

use super::tflite::{Activation, Kind, Model, Padding, R, same_pads};

/// Who reads the graph: the same sums, in the words each of them knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reader {
    /// `tract-onnx` 0.22, which needs the 2× resize written its own way.
    Tract,
    /// The Windows ML that's part of Windows 11, which reads up to opset 12.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Windows,
}

impl Reader {
    /// 14 is the first with HardSwish. In both ReduceMean still takes `axes` as an attribute.
    fn opset(self) -> i64 {
        match self {
            Reader::Tract => 14,
            Reader::Windows => 12,
        }
    }
}

#[derive(Default)]
struct Pb(Vec<u8>);

impl Pb {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    fn int(&mut self, field: u32, v: i64) {
        self.varint(u64::from(field << 3));
        self.varint(v as u64);
    }
    fn bytes(&mut self, field: u32, b: &[u8]) {
        self.varint(u64::from(field << 3 | 2));
        self.varint(b.len() as u64);
        self.0.extend_from_slice(b);
    }
    fn str(&mut self, field: u32, s: &str) {
        self.bytes(field, s.as_bytes());
    }
    fn msg(&mut self, field: u32, m: Pb) {
        self.bytes(field, &m.0);
    }
}

const FLOAT: i64 = 1;
const INT64: i64 = 7;

/// TensorProto: dims 1, data_type 2, name 8, raw_data 9.
fn tensor(name: &str, dims: &[usize], data_type: i64, raw: &[u8]) -> Pb {
    let mut t = Pb::default();
    for &d in dims {
        t.int(1, d as i64);
    }
    t.int(2, data_type);
    t.str(8, name);
    t.bytes(9, raw);
    t
}

fn f32_tensor(name: &str, dims: &[usize], values: &[f32]) -> Pb {
    assert_eq!(dims.iter().product::<usize>(), values.len(), "{name}");
    let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    tensor(name, dims, FLOAT, &raw)
}

fn i64_tensor(name: &str, values: &[i64]) -> Pb {
    let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    tensor(name, &[values.len()], INT64, &raw)
}

/// ValueInfoProto (name 1, type 2) of a float tensor: TypeProto.tensor_type 1 →
/// elem_type 1, shape 2 → dim 1 → dim_value 1.
fn value_info(name: &str, dims: &[usize]) -> Pb {
    let mut shape = Pb::default();
    for &d in dims {
        let mut dim = Pb::default();
        dim.int(1, d as i64);
        shape.msg(1, dim);
    }
    let mut tt = Pb::default();
    tt.int(1, FLOAT);
    tt.msg(2, shape);
    let mut ty = Pb::default();
    ty.msg(1, tt);
    let mut v = Pb::default();
    v.str(1, name);
    v.msg(2, ty);
    v
}

enum Attr<'a> {
    Int(i64),
    Float(f32),
    Ints(&'a [i64]),
    Str(&'a str),
}

/// AttributeProto: name 1, f 2, i 3, s 4, ints 8, type 20 (FLOAT 1, INT 2, STRING 3, INTS 7).
fn attribute(name: &str, value: Attr) -> Pb {
    let mut a = Pb::default();
    a.str(1, name);
    match value {
        Attr::Int(i) => {
            a.int(3, i);
            a.int(20, 2);
        }
        Attr::Float(f) => {
            // The one field here that isn't a varint: 32 bits, wire type 5.
            a.varint(2 << 3 | 5);
            a.0.extend_from_slice(&f.to_le_bytes());
            a.int(20, 1);
        }
        Attr::Str(s) => {
            a.str(4, s);
            a.int(20, 3);
        }
        Attr::Ints(v) => {
            for &i in v {
                a.int(8, i);
            }
            a.int(20, 7);
        }
    }
    a
}

/// NodeProto: input 1, output 2, name 3, op_type 4, attribute 5.
fn node(op: &str, name: &str, inputs: &[&str], outputs: &[&str], attrs: Vec<(&str, Attr)>) -> Pb {
    let mut n = Pb::default();
    for i in inputs {
        n.str(1, i);
    }
    for o in outputs {
        n.str(2, o);
    }
    n.str(3, name);
    n.str(4, op);
    for (k, v) in attrs {
        n.msg(5, attribute(k, v));
    }
    n
}

/// `[a,b,c,d]`-shaped `values` permuted so that output axis i is input axis `perm[i]`.
fn permute4(values: &[f32], shape: [usize; 4], perm: [usize; 4]) -> (Vec<f32>, Vec<usize>) {
    let out_shape: Vec<usize> = perm.iter().map(|&p| shape[p]).collect();
    let strides = [
        shape[1] * shape[2] * shape[3],
        shape[2] * shape[3],
        shape[3],
        1,
    ];
    let mut out = Vec::with_capacity(values.len());
    for a in 0..out_shape[0] {
        for b in 0..out_shape[1] {
            for c in 0..out_shape[2] {
                for d in 0..out_shape[3] {
                    let idx = [a, b, c, d];
                    let mut src = 0;
                    for i in 0..4 {
                        src += idx[i] * strides[perm[i]];
                    }
                    out.push(values[src]);
                }
            }
        }
    }
    (out, out_shape)
}

fn shape4(s: &[usize]) -> R<[usize; 4]> {
    s.try_into()
        .map_err(|_| format!("expected 4 dims, got {s:?}"))
}

/// A fused activation after an op that wrote `pre`.
fn continue_act(
    nodes: &mut Vec<Pb>,
    inits: &mut std::collections::BTreeMap<String, Pb>,
    act: Activation,
    id: &str,
    pre: &str,
    out: &str,
) {
    match act {
        Activation::None => {}
        Activation::Relu => nodes.push(node("Relu", &format!("{id}_act"), &[pre], &[out], vec![])),
        Activation::Relu6 => {
            let (lo, hi) = (format!("{id}_lo"), format!("{id}_hi"));
            inits.insert(lo.clone(), f32_tensor(&lo, &[], &[0.0]));
            inits.insert(hi.clone(), f32_tensor(&hi, &[], &[6.0]));
            nodes.push(node(
                "Clip",
                &format!("{id}_act"),
                &[pre, &lo, &hi],
                &[out],
                vec![],
            ));
        }
    }
}

/// The graph's input name (NHWC float, as the TFLite file's) and output name (NHWC).
pub(crate) const INPUT: &str = "input_nhwc";
pub(crate) const OUTPUT: &str = "mask_nhwc";

/// `m` as an ONNX file for `reader`.
pub(crate) fn convert(m: &Model, reader: Reader) -> R<Vec<u8>> {
    let mut graph = Pb::default();
    // Initializers by name: a constant used twice is written once.
    let mut inits = std::collections::BTreeMap::new();
    let mut nodes = Vec::new();
    let name = |t: usize| m.tensors[t].name.clone();

    let [input] = m.inputs[..] else {
        return Err("one input expected".into());
    };
    let [output] = m.outputs[..] else {
        return Err("one output expected".into());
    };
    nodes.push(node(
        "Transpose",
        "to_nchw",
        &[INPUT],
        &[&name(input)],
        vec![("perm", Attr::Ints(&[0, 3, 1, 2]))],
    ));

    for (i, op) in m.ops.iter().enumerate() {
        let id = format!("op{i}");
        let out = name(op.outputs[0]);
        let pre = format!("{out}__pre");
        let x = name(op.inputs[0]);
        // Where the op itself writes: straight to `out`, or to `pre` for a fused activation.
        let (target, act) = match op.kind {
            Kind::Conv { act, .. }
            | Kind::Depthwise { act, .. }
            | Kind::Add { act }
            | Kind::Mul { act }
                if act != Activation::None =>
            {
                (pre.clone(), act)
            }
            _ => (out.clone(), Activation::None),
        };
        match &op.kind {
            Kind::Conv {
                padding,
                stride,
                dilation,
                ..
            }
            | Kind::Depthwise {
                padding,
                stride,
                dilation,
                ..
            } => {
                let depthwise = matches!(op.kind, Kind::Depthwise { .. });
                let in_shape = shape4(&m.tensors[op.inputs[0]].shape)?;
                let w_shape = shape4(&m.tensors[op.inputs[1]].shape)?;
                let (w, w_dims) = if depthwise {
                    permute4(m.f32s(op.inputs[1])?, w_shape, [3, 0, 1, 2])
                } else {
                    permute4(m.f32s(op.inputs[1])?, w_shape, [0, 3, 1, 2])
                };
                if let Kind::Depthwise { multiplier, .. } = op.kind
                    && w_shape[3] != in_shape[3] * multiplier
                {
                    return Err(format!("{id}: depthwise filter of {} channels", w_shape[3]));
                }
                let (kh, kw) = (w_shape[1], w_shape[2]);
                let (pt, pb, pl, pr) = match padding {
                    Padding::Valid => (0, 0, 0, 0),
                    Padding::Same => {
                        let (t, b) = same_pads(in_shape[1], kh, stride[0], dilation[0]);
                        let (l, r) = same_pads(in_shape[2], kw, stride[1], dilation[1]);
                        (t, b, l, r)
                    }
                };
                let w_name = format!("{id}_w");
                let b_name = name(op.inputs[2]);
                inits.insert(w_name.clone(), f32_tensor(&w_name, &w_dims, &w));
                inits.insert(
                    b_name.clone(),
                    f32_tensor(
                        &b_name,
                        &[m.tensors[op.inputs[2]].shape.iter().product()],
                        m.f32s(op.inputs[2])?,
                    ),
                );
                let group = if depthwise { in_shape[3] as i64 } else { 1 };
                let pads = [pt as i64, pl as i64, pb as i64, pr as i64];
                nodes.push(node(
                    "Conv",
                    &id,
                    &[&x, &w_name, &b_name],
                    &[&target],
                    vec![
                        ("kernel_shape", Attr::Ints(&[kh as i64, kw as i64])),
                        ("strides", Attr::Ints(&[stride[0] as i64, stride[1] as i64])),
                        (
                            "dilations",
                            Attr::Ints(&[dilation[0] as i64, dilation[1] as i64]),
                        ),
                        ("pads", Attr::Ints(&pads)),
                        ("group", Attr::Int(group)),
                    ],
                ));
            }
            Kind::TransposeConvBias { padding, stride } => {
                let w_shape = shape4(&m.tensors[op.inputs[1]].shape)?;
                let out_shape = shape4(&m.tensors[op.outputs[0]].shape)?;
                let (w, w_dims) = permute4(m.f32s(op.inputs[1])?, w_shape, [3, 0, 1, 2]);
                let (kh, kw) = (w_shape[1], w_shape[2]);
                // TF pads a transposed conv as the forward conv from its output would be.
                let (pt, pb, pl, pr) = match padding {
                    Padding::Valid => (0, 0, 0, 0),
                    Padding::Same => {
                        let (t, b) = same_pads(out_shape[1], kh, stride[0], 1);
                        let (l, r) = same_pads(out_shape[2], kw, stride[1], 1);
                        (t, b, l, r)
                    }
                };
                let w_name = format!("{id}_w");
                let b_name = name(op.inputs[2]);
                inits.insert(w_name.clone(), f32_tensor(&w_name, &w_dims, &w));
                inits.insert(
                    b_name.clone(),
                    f32_tensor(
                        &b_name,
                        &[m.tensors[op.inputs[2]].shape.iter().product()],
                        m.f32s(op.inputs[2])?,
                    ),
                );
                let pads = [pt as i64, pl as i64, pb as i64, pr as i64];
                nodes.push(node(
                    "ConvTranspose",
                    &id,
                    &[&x, &w_name, &b_name],
                    &[&target],
                    vec![
                        ("kernel_shape", Attr::Ints(&[kh as i64, kw as i64])),
                        ("strides", Attr::Ints(&[stride[0] as i64, stride[1] as i64])),
                        ("pads", Attr::Ints(&pads)),
                    ],
                ));
            }
            Kind::Add { .. } | Kind::Mul { .. } => {
                let op_type = if matches!(op.kind, Kind::Add { .. }) {
                    "Add"
                } else {
                    "Mul"
                };
                let y = name(op.inputs[1]);
                if m.tensors[op.inputs[0]].data.is_some() || m.tensors[op.inputs[1]].data.is_some()
                {
                    return Err(format!("{id}: constant operand not handled"));
                }
                nodes.push(node(op_type, &id, &[&x, &y], &[&target], vec![]));
            }
            Kind::Mean { keep_dims } => {
                let axes: Vec<i64> = m
                    .i32s(op.inputs[1])?
                    .iter()
                    .map(|&a| [0, 2, 3, 1][a as usize])
                    .collect();
                nodes.push(node(
                    "ReduceMean",
                    &id,
                    &[&x],
                    &[&target],
                    vec![
                        ("axes", Attr::Ints(&axes)),
                        ("keepdims", Attr::Int(i64::from(*keep_dims))),
                    ],
                ));
            }
            Kind::ResizeBilinear {
                align_corners,
                half_pixel,
            } => {
                let in_shape = shape4(&m.tensors[op.inputs[0]].shape)?;
                let size = m.i32s(op.inputs[1])?;
                let doubles = size == [2 * in_shape[1] as i32, 2 * in_shape[2] as i32];
                let doubles = *half_pixel && !*align_corners && doubles;
                if reader == Reader::Windows {
                    if !doubles {
                        return Err(format!("{id}: only a 2x resize is written for Windows"));
                    }
                    // Before opset 13 `roi` and `scales` have to be there, `roi` empty.
                    for (name, dims, values) in [
                        ("no_roi", &[0][..], &[][..]),
                        ("twice", &[4], &[1.0, 1.0, 2.0, 2.0]),
                    ] {
                        inits.insert(name.into(), f32_tensor(name, dims, values));
                    }
                    nodes.push(node(
                        "Resize",
                        &id,
                        &[&x, "no_roi", "twice"],
                        &[&target],
                        vec![
                            ("mode", Attr::Str("linear")),
                            ("coordinate_transformation_mode", Attr::Str("half_pixel")),
                        ],
                    ));
                    continue_act(&mut nodes, &mut inits, act, &id, &pre, &out);
                    continue;
                }
                if doubles {
                    // Exactly 2×, half-pixel centres (all three in this model). tract 0.22's
                    // Resize extrapolates at the first row and column (it doesn't clamp the
                    // source coordinate, as TF and ONNX do). Repeat the edge once, resize
                    // that to twice its size, and crop 2 from each side: the cropped rows
                    // and columns are the only ones that read outside, so this is exact.
                    let [n, h, w, c] = in_shape;
                    let names = ["pads", "padded", "sizes", "big", "starts", "ends", "axes"]
                        .map(|k| format!("{id}_{k}"));
                    let [pads_name, padded, sizes, big, starts, ends, axes] = &names;
                    inits.insert(
                        pads_name.clone(),
                        i64_tensor(pads_name, &[0, 0, 1, 1, 0, 0, 1, 1]),
                    );
                    inits.insert(
                        sizes.clone(),
                        i64_tensor(
                            sizes,
                            &[n as i64, c as i64, 2 * h as i64 + 4, 2 * w as i64 + 4],
                        ),
                    );
                    inits.insert(starts.clone(), i64_tensor(starts, &[2, 2]));
                    inits.insert(
                        ends.clone(),
                        i64_tensor(ends, &[2 * h as i64 + 2, 2 * w as i64 + 2]),
                    );
                    inits.insert(axes.clone(), i64_tensor(axes, &[2, 3]));
                    nodes.push(node(
                        "Pad",
                        &format!("{id}_pad"),
                        &[&x, pads_name],
                        &[padded],
                        vec![("mode", Attr::Str("edge"))],
                    ));
                    nodes.push(node(
                        "Resize",
                        &id,
                        &[padded, "", "", sizes],
                        &[big],
                        vec![
                            ("mode", Attr::Str("linear")),
                            ("coordinate_transformation_mode", Attr::Str("half_pixel")),
                        ],
                    ));
                    nodes.push(node(
                        "Slice",
                        &format!("{id}_crop"),
                        &[big, starts, ends, axes],
                        &[&target],
                        vec![],
                    ));
                    continue_act(&mut nodes, &mut inits, act, &id, &pre, &out);
                    continue;
                }
                let sizes_name = format!("{id}_sizes");
                inits.insert(
                    sizes_name.clone(),
                    i64_tensor(
                        &sizes_name,
                        &[
                            in_shape[0] as i64,
                            in_shape[3] as i64,
                            i64::from(size[0]),
                            i64::from(size[1]),
                        ],
                    ),
                );
                let mode = match (align_corners, half_pixel) {
                    (true, _) => "align_corners",
                    (false, true) => "half_pixel",
                    (false, false) => "asymmetric",
                };
                nodes.push(node(
                    "Resize",
                    &id,
                    &[&x, "", "", &sizes_name],
                    &[&target],
                    vec![
                        ("mode", Attr::Str("linear")),
                        ("coordinate_transformation_mode", Attr::Str(mode)),
                    ],
                ));
            }
            Kind::HardSwish if reader == Reader::Windows => {
                // What HardSwish is, in parts opset 12 has: x · HardSigmoid(x).
                let gate = format!("{id}_gate");
                let sixth = ("alpha", Attr::Float(1.0 / 6.0));
                let half = ("beta", Attr::Float(0.5));
                let of = format!("{id}_sigmoid");
                nodes.push(node("HardSigmoid", &of, &[&x], &[&gate], vec![sixth, half]));
                nodes.push(node("Mul", &id, &[&x, &gate], &[&target], vec![]));
            }
            Kind::HardSwish => nodes.push(node("HardSwish", &id, &[&x], &[&target], vec![])),
            Kind::Relu => nodes.push(node("Relu", &id, &[&x], &[&target], vec![])),
            Kind::Logistic => nodes.push(node("Sigmoid", &id, &[&x], &[&target], vec![])),
        }
        continue_act(&mut nodes, &mut inits, act, &id, &pre, &out);
    }
    nodes.push(node(
        "Transpose",
        "to_nhwc",
        &[&name(output)],
        &[OUTPUT],
        vec![("perm", Attr::Ints(&[0, 2, 3, 1]))],
    ));

    // GraphProto: node 1, name 2, initializer 5, input 11, output 12.
    for n in nodes {
        graph.msg(1, n);
    }
    graph.str(2, "selfie_segmenter_landscape");
    for (_, t) in inits {
        graph.msg(5, t);
    }
    graph.msg(11, value_info(INPUT, &m.tensors[input].shape));
    graph.msg(12, value_info(OUTPUT, &m.tensors[output].shape));

    // ModelProto: ir_version 1, producer_name 2, graph 7, opset_import 8 (domain 1, version 2).
    let mut model = Pb::default();
    model.int(1, 7);
    model.str(2, "yapp (tflite to onnx by hand)");
    model.msg(7, graph);
    let mut opset = Pb::default();
    opset.str(1, "");
    opset.int(2, reader.opset());
    model.msg(8, opset);
    Ok(model.0)
}
