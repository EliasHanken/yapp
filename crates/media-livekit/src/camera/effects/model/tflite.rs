//! A TFLite model read by hand: just the operators the selfie segmenter uses, enough to
//! convert it for tract ([`super::onnx`]) and, in tests, to run it naively for checking
//! (`reference.rs`). From the camera spike (docs/research/camera-effects.md).
//!
//! Reads TFLite's flatbuffer schema (tensorflow/lite/schema/schema.fbs) with bounds checks
//! on every read; the file is data. `DEQUANTIZE` of a constant half-float tensor is done
//! here, so later stages see 32-bit float constants only.

pub(crate) type R<T> = Result<T, String>;

/// A bounds-checked view of a flatbuffer.
struct Fb<'a>(&'a [u8]);

impl<'a> Fb<'a> {
    fn bytes(&self, at: usize, n: usize) -> R<&'a [u8]> {
        self.0
            .get(at..at.checked_add(n).ok_or("overflow")?)
            .ok_or_else(|| format!("read past the end at {at}+{n}"))
    }
    fn u8(&self, at: usize) -> R<u8> {
        Ok(self.bytes(at, 1)?[0])
    }
    fn u16(&self, at: usize) -> R<u16> {
        Ok(u16::from_le_bytes(
            self.bytes(at, 2)?.try_into().unwrap_or_default(),
        ))
    }
    fn u32(&self, at: usize) -> R<u32> {
        Ok(u32::from_le_bytes(
            self.bytes(at, 4)?.try_into().unwrap_or_default(),
        ))
    }
    fn i32(&self, at: usize) -> R<i32> {
        Ok(i32::from_le_bytes(
            self.bytes(at, 4)?.try_into().unwrap_or_default(),
        ))
    }
    /// Follows a forward `uoffset` stored at `at`.
    fn deref(&self, at: usize) -> R<usize> {
        at.checked_add(self.u32(at)? as usize)
            .ok_or_else(|| "overflow".into())
    }
    /// Where field `index` of the table at `table` is stored, if present.
    fn field(&self, table: usize, index: usize) -> R<Option<usize>> {
        let vtable = usize::try_from(table as i64 - i64::from(self.i32(table)?))
            .map_err(|_| "bad vtable")?;
        let vt_len = self.u16(vtable)? as usize;
        let slot = 4 + 2 * index;
        if slot + 2 > vt_len {
            return Ok(None);
        }
        let off = self.u16(vtable + slot)? as usize;
        Ok((off != 0).then_some(table + off))
    }
    fn table_field(&self, table: usize, index: usize) -> R<Option<usize>> {
        self.field(table, index)?
            .map(|at| self.deref(at))
            .transpose()
    }
    /// A vector field: (first element, length).
    fn vector(&self, table: usize, index: usize) -> R<Option<(usize, usize)>> {
        match self.table_field(table, index)? {
            Some(v) => Ok(Some((v + 4, self.u32(v)? as usize))),
            None => Ok(None),
        }
    }
    fn tables(&self, table: usize, index: usize) -> R<Vec<usize>> {
        let Some((start, len)) = self.vector(table, index)? else {
            return Ok(Vec::new());
        };
        (0..len).map(|i| self.deref(start + 4 * i)).collect()
    }
    fn ints(&self, table: usize, index: usize) -> R<Vec<i32>> {
        let Some((start, len)) = self.vector(table, index)? else {
            return Ok(Vec::new());
        };
        (0..len).map(|i| self.i32(start + 4 * i)).collect()
    }
    fn string(&self, table: usize, index: usize) -> R<Option<String>> {
        match self.vector(table, index)? {
            Some((start, len)) => Ok(Some(
                String::from_utf8_lossy(self.bytes(start, len)?).into(),
            )),
            None => Ok(None),
        }
    }
    fn byte_vec(&self, table: usize, index: usize) -> R<&'a [u8]> {
        match self.vector(table, index)? {
            Some((start, len)) => self.bytes(start, len),
            None => Ok(&[]),
        }
    }
    fn scalar_u8(&self, table: usize, index: usize, default: u8) -> R<u8> {
        self.field(table, index)?
            .map_or(Ok(default), |at| self.u8(at))
    }
    fn scalar_i32(&self, table: usize, index: usize, default: i32) -> R<i32> {
        self.field(table, index)?
            .map_or(Ok(default), |at| self.i32(at))
    }
}

/// IEEE half to single precision.
fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let frac = u32::from(h & 0x3ff);
    let bits = match (exp, frac) {
        (0, 0) => sign,
        (0, _) => {
            // Subnormal: normalise.
            let mut e = 127 - 15 + 1;
            let mut f = frac;
            while f & 0x400 == 0 {
                f <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((f & 0x3ff) << 13)
        }
        (0x1f, 0) => sign | 0x7f80_0000,
        (0x1f, _) => sign | 0x7fc0_0000,
        _ => sign | ((exp + 127 - 15) << 23) | (frac << 13),
    };
    f32::from_bits(bits)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Padding {
    Same,
    Valid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    None,
    Relu,
    Relu6,
}

#[derive(Clone, Debug)]
pub(crate) enum Kind {
    Conv {
        padding: Padding,
        stride: [usize; 2],
        dilation: [usize; 2],
        act: Activation,
    },
    Depthwise {
        padding: Padding,
        stride: [usize; 2],
        dilation: [usize; 2],
        multiplier: usize,
        act: Activation,
    },
    Add {
        act: Activation,
    },
    Mul {
        act: Activation,
    },
    Mean {
        keep_dims: bool,
    },
    ResizeBilinear {
        align_corners: bool,
        half_pixel: bool,
    },
    HardSwish,
    Relu,
    Logistic,
    /// MediaPipe's custom `Convolution2DTransposeBias`: transposed conv plus bias.
    TransposeConvBias {
        padding: Padding,
        stride: [usize; 2],
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Op {
    pub(crate) kind: Kind,
    pub(crate) inputs: Vec<usize>,
    pub(crate) outputs: Vec<usize>,
}

#[derive(Clone, Debug)]
pub(crate) enum Data {
    F32(Vec<f32>),
    I32(Vec<i32>),
}

#[derive(Clone, Debug)]
pub(crate) struct Tensor {
    pub(crate) name: String,
    pub(crate) shape: Vec<usize>,
    /// Constants (half floats already widened).
    pub(crate) data: Option<Data>,
}

#[derive(Clone, Debug)]
pub(crate) struct Model {
    pub(crate) tensors: Vec<Tensor>,
    pub(crate) ops: Vec<Op>,
    pub(crate) inputs: Vec<usize>,
    pub(crate) outputs: Vec<usize>,
}

impl Model {
    pub(crate) fn f32s(&self, t: usize) -> R<&[f32]> {
        match &self.tensors[t].data {
            Some(Data::F32(v)) => Ok(v),
            _ => Err(format!(
                "tensor {} is not a float constant",
                self.tensors[t].name
            )),
        }
    }
    pub(crate) fn i32s(&self, t: usize) -> R<&[i32]> {
        match &self.tensors[t].data {
            Some(Data::I32(v)) => Ok(v),
            _ => Err(format!(
                "tensor {} is not an int constant",
                self.tensors[t].name
            )),
        }
    }
}

fn activation(code: u8) -> R<Activation> {
    match code {
        0 => Ok(Activation::None),
        1 => Ok(Activation::Relu),
        3 => Ok(Activation::Relu6),
        c => Err(format!("fused activation {c} not supported")),
    }
}

fn padding(code: u8) -> R<Padding> {
    match code {
        0 => Ok(Padding::Same),
        1 => Ok(Padding::Valid),
        c => Err(format!("padding {c}")),
    }
}

pub(crate) fn parse(bytes: &[u8]) -> R<Model> {
    let fb = Fb(bytes);
    if fb.bytes(4, 4)? != b"TFL3" {
        return Err("not a TFLite file".into());
    }
    let model = fb.deref(0)?;
    let buffers = fb.tables(model, 4)?;
    // (builtin code, custom name) per operator code.
    let codes = fb
        .tables(model, 1)?
        .into_iter()
        .map(|c| {
            let deprecated = i32::from(fb.scalar_u8(c, 0, 0)? as i8);
            Ok((fb.scalar_i32(c, 3, 0)?.max(deprecated), fb.string(c, 1)?))
        })
        .collect::<R<Vec<_>>>()?;
    let subgraphs = fb.tables(model, 2)?;
    let [sub] = subgraphs[..] else {
        return Err(format!("{} subgraphs, expected one", subgraphs.len()));
    };

    let mut tensors = Vec::new();
    for t in fb.tables(sub, 0)? {
        let name = fb.string(t, 3)?.unwrap_or_default();
        let shape = fb
            .ints(t, 0)?
            .into_iter()
            .map(|d| usize::try_from(d).map_err(|_| "negative dim"))
            .collect::<Result<Vec<_>, _>>()?;
        let ty = fb.scalar_u8(t, 1, 0)?;
        let buffer = fb.field(t, 2)?.map_or(Ok(0), |at| fb.u32(at))? as usize;
        let raw = match buffers.get(buffer) {
            Some(&b) => fb.byte_vec(b, 0)?,
            None => &[],
        };
        let data = if raw.is_empty() {
            None
        } else {
            match ty {
                0 => Some(Data::F32(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| f32::from_le_bytes(*c))
                        .collect(),
                )),
                1 => Some(Data::F32(
                    raw.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| f16_to_f32(u16::from_le_bytes(*c)))
                        .collect(),
                )),
                2 => Some(Data::I32(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| i32::from_le_bytes(*c))
                        .collect(),
                )),
                t => return Err(format!("{name}: constant of type {t}")),
            }
        };
        tensors.push(Tensor { name, shape, data });
    }
    let index = |v: Vec<i32>| {
        v.into_iter()
            .map(|i| usize::try_from(i).map_err(|_| "optional tensor".to_string()))
            .collect::<R<Vec<_>>>()
    };

    let mut ops = Vec::new();
    for op in fb.tables(sub, 3)? {
        let code = fb.field(op, 0)?.map_or(Ok(0), |at| fb.u32(at))? as usize;
        let (builtin, custom) = codes.get(code).ok_or("bad opcode index")?.clone();
        let inputs = index(fb.ints(op, 1)?)?;
        let outputs = index(fb.ints(op, 2)?)?;
        let opts = fb.table_field(op, 4)?;
        let o = |i: usize, d: u8| opts.map_or(Ok(d), |t| fb.scalar_u8(t, i, d));
        let oi = |i: usize, d: i32| opts.map_or(Ok(d), |t| fb.scalar_i32(t, i, d));
        let kind = match (builtin, custom.as_deref()) {
            (3, None) => Kind::Conv {
                padding: padding(o(0, 0)?)?,
                stride: [oi(2, 1)? as usize, oi(1, 1)? as usize],
                act: activation(o(3, 0)?)?,
                dilation: [oi(5, 1)? as usize, oi(4, 1)? as usize],
            },
            (4, None) => Kind::Depthwise {
                padding: padding(o(0, 0)?)?,
                stride: [oi(2, 1)? as usize, oi(1, 1)? as usize],
                multiplier: oi(3, 1)? as usize,
                act: activation(o(4, 0)?)?,
                dilation: [oi(6, 1)? as usize, oi(5, 1)? as usize],
            },
            (0, None) => Kind::Add {
                act: activation(o(0, 0)?)?,
            },
            (18, None) => Kind::Mul {
                act: activation(o(0, 0)?)?,
            },
            (40, None) => Kind::Mean {
                keep_dims: o(0, 0)? != 0,
            },
            (23, None) => Kind::ResizeBilinear {
                align_corners: o(2, 0)? != 0,
                half_pixel: o(3, 0)? != 0,
            },
            (117, None) => Kind::HardSwish,
            (19, None) => Kind::Relu,
            (14, None) => Kind::Logistic,
            (6, None) => {
                // A constant widened at load: the output is the input's values.
                let data = tensors[inputs[0]]
                    .data
                    .clone()
                    .ok_or("DEQUANTIZE of a non-constant")?;
                tensors[outputs[0]].data = Some(data);
                continue;
            }
            (32, Some("Convolution2DTransposeBias")) => {
                // TfLiteTransposeConvParams: padding (TfLitePadding: 1 same, 2 valid), stride w, h.
                let raw = fb.byte_vec(op, 5)?;
                let word = |i: usize| {
                    raw.get(4 * i..4 * i + 4)
                        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .ok_or("short custom options")
                };
                let padding = match word(0)? {
                    1 => Padding::Same,
                    2 => Padding::Valid,
                    p => return Err(format!("transpose conv padding {p}")),
                };
                Kind::TransposeConvBias {
                    padding,
                    stride: [word(2)? as usize, word(1)? as usize],
                }
            }
            (b, c) => return Err(format!("operator {b} {c:?} not supported")),
        };
        ops.push(Op {
            kind,
            inputs,
            outputs,
        });
    }
    Ok(Model {
        tensors,
        ops,
        inputs: index(fb.ints(sub, 1)?)?,
        outputs: index(fb.ints(sub, 2)?)?,
    })
}

/// TF's SAME padding for one axis: (before, after).
pub(crate) fn same_pads(
    input: usize,
    kernel: usize,
    stride: usize,
    dilation: usize,
) -> (usize, usize) {
    let effective = (kernel - 1) * dilation + 1;
    let out = input.div_ceil(stride);
    let total = ((out - 1) * stride + effective).saturating_sub(input);
    (total / 2, total - total / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_widen() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x3555), 0.333_251_95);
        assert_eq!(f16_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(f16_to_f32(0x7bff), 65504.0);
    }

    #[test]
    fn same_padding_matches_tf() {
        assert_eq!(same_pads(144, 3, 2, 1), (0, 1));
        assert_eq!(same_pads(144, 3, 1, 1), (1, 1));
        assert_eq!(same_pads(9, 5, 1, 1), (2, 2));
    }
}
