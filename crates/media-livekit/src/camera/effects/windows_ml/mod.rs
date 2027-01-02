//! Our own model on the Windows ML that's part of Windows 11 (`Windows.AI.MachineLearning`),
//! on one thread of the processor: the same outline as `tract` finds ([`super::model`]), in
//! 2 ms where that takes 16 (one computer, a Ryzen 7 9800X3D). Nothing is shipped for it, and
//! no graphics chip is asked.
//!
//! It's what [`super::finder`] asks first, where it's on. Our model on `tract` takes over by
//! the rules there when Windows ML is missing, fails, or keeps a picture waiting too long.
#![allow(unsafe_code)] // Windows ML's native side; each block says why it is sound.

#[cfg(test)]
mod cost;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use windows::AI::MachineLearning::{
    LearningModel, LearningModelBinding, LearningModelDevice, LearningModelDeviceKind,
    LearningModelSession, LearningModelSessionOptions, TensorFloat,
};
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::System::WinRT::ML::{ILearningModelSessionOptionsNative, ITensorNative};
use windows::core::{HSTRING, Interface};

use super::compositor::model_input;
use super::frame::I420;
use super::masks::{MakeSegmenter, Of, Outline, Segmenter};
use super::model::onnx::{self, Reader};
use super::model::{self, MASK_H, MASK_W, tflite};
use crate::capture::win_build;

/// Whether the app asks Windows at all. Off until it's measured on an ordinary laptop
/// (#1021): `measure_outline_by_windows` in `cost.rs` does that in a minute.
const ON: bool = false;
/// Windows 11, the first whose Windows ML reads opset 12.
const FIRST_BUILD: u32 = 22_000;
/// Left alone it keeps more than four cores busy, for a fraction of a millisecond.
const THREADS: u32 = 1;

/// Windows' outline, if it's on and this Windows has it. Asks nothing of Windows ML yet.
pub(crate) fn outline() -> Option<MakeSegmenter> {
    (ON && recent_enough()).then(maker)
}

fn recent_enough() -> bool {
    win_build::number().is_some_and(|build| build >= FIRST_BUILD)
}

fn maker() -> MakeSegmenter {
    Arc::new(|| Ok(Box::new(WindowsMl::load()?) as Box<dyn Segmenter>))
}

/// The model in Windows ML, set up, with the memory it reads from and writes to.
struct WindowsMl {
    session: LearningModelSession,
    binding: LearningModelBinding,
    input: TensorFloat,
    output: TensorFloat,
}

/// `what` didn't work, with Windows' number for why.
fn not(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("{what}: 0x{:08X} {}", e.code().0, e.message())
}

impl WindowsMl {
    /// Converts the compiled-in model and hands it to Windows: not on a capture thread.
    fn load() -> Result<Self, String> {
        let read = tflite::parse(model::MODEL).map_err(|e| format!("reading the model: {e}"))?;
        let file = onnx::convert(&read, Reader::Windows)
            .map_err(|e| format!("converting the model: {e}"))?;
        let model = given_to_windows(&file).map_err(not("giving Windows the model"))?;

        let options = LearningModelSessionOptions::new().map_err(not("Windows ML's options"))?;
        let native: ILearningModelSessionOptionsNative =
            options.cast().map_err(not("Windows ML's native options"))?;
        // SAFETY: a live object, and a plain number.
        unsafe { native.SetIntraOpNumThreadsOverride(THREADS) }.map_err(not("one thread"))?;
        let processor = LearningModelDevice::Create(LearningModelDeviceKind::Cpu)
            .map_err(not("the processor"))?;
        let session = LearningModelSession::CreateFromModelOnDeviceWithSessionOptions(
            &model, &processor, &options,
        )
        .map_err(not("setting the model up"))?;
        let binding =
            LearningModelBinding::CreateFromSession(&session).map_err(not("its binding"))?;
        Ok(WindowsMl {
            session,
            binding,
            input: tensor(3).map_err(not("memory for the picture"))?,
            output: tensor(1).map_err(not("memory for the outline"))?,
        })
    }

    /// The person in `frame`.
    fn find(&mut self, frame: &I420) -> Result<Outline, String> {
        let input = values(&self.input, 3)?;
        // SAFETY: as many floats as `values` checked, alive as long as the tensor is. Only
        // this thread is at it: `self` is borrowed alone, and Windows ML reads it during
        // `Evaluate` only, which returns when it's done.
        model_input(frame, unsafe { &mut *input });
        for (name, tensor) in [(onnx::INPUT, &self.input), (onnx::OUTPUT, &self.output)] {
            (self.binding.Bind(&HSTRING::from(name), tensor)).map_err(not("binding"))?;
        }
        let done = (self.session.Evaluate(&self.binding, &HSTRING::new()))
            .map_err(not("running the model"))?;
        if !done.Succeeded().map_err(not("asking how it went"))? {
            let why = done.ErrorStatus().unwrap_or(-1);
            return Err(format!("running the model: 0x{why:08X}"));
        }
        // SAFETY: as above, and Windows ML is done writing it.
        model::outline(unsafe { &*values(&self.output, 1)? })
    }
}

impl Segmenter for WindowsMl {
    fn segment(&mut self, frame: &I420, _: Of) -> Result<Outline, String> {
        self.find(frame)
    }
}

/// Windows ML reads a model from a file or a stream: this one is in memory only.
fn given_to_windows(file: &[u8]) -> windows::core::Result<LearningModel> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(file)?;
    writer.StoreAsync()?.join()?;
    writer.FlushAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    LearningModel::LoadFromStream(&RandomAccessStreamReference::CreateFromStream(&stream)?)
}

/// A tensor of the mask's size with so many `channels`, as the model has them (NHWC).
fn tensor(channels: usize) -> windows::core::Result<TensorFloat> {
    let shape = [1, MASK_H, MASK_W, channels].map(|n| n as i64);
    let zeros = vec![0.0; MASK_H * MASK_W * channels];
    TensorFloat::CreateFromShapeArrayAndDataArray(&shape, &zeros)
}

/// The floats in one of those, where Windows keeps them.
fn values(tensor: &TensorFloat, channels: usize) -> Result<*mut [f32], String> {
    let native: ITensorNative = tensor.cast().map_err(not("a tensor's memory"))?;
    let (mut at, mut bytes) = (std::ptr::null_mut(), 0);
    // SAFETY: a live tensor on the processor's side, and places for its address and length.
    unsafe { native.GetBuffer(&mut at, &mut bytes) }.map_err(not("a tensor's memory"))?;
    let wanted = MASK_H * MASK_W * channels;
    let at = at.cast::<f32>();
    if at.is_null() || !at.is_aligned() || bytes as usize != wanted * size_of::<f32>() {
        return Err(format!("a tensor of {bytes} bytes, not {wanted} floats"));
    }
    Ok(std::ptr::slice_from_raw_parts_mut(at, wanted))
}
