// Copyright 2026 LiveKit, Inc.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! An H.264 encoder of the application's own for shared screens, tried before libwebrtc's.
//! Only on Windows.

use std::{
    panic::{self, AssertUnwindSafe},
    sync::OnceLock,
};

#[cxx::bridge(namespace = "livekit_ffi")]
pub mod ffi {
    /// What an encoder is opened for. Both sides are even.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct H264Wanted {
        pub width: u32,
        pub height: u32,
        pub fps: u32,
        /// Bits a second at the start, and the most it will be told.
        pub start_bps: u32,
        pub max_bps: u32,
        /// The share went on before, with an encoder that [`H264Encoder::owes_ms`] so much when
        /// it was let go of: it's opened anew, as for another size.
        pub goes_on: bool,
        pub owes_ms: u32,
    }

    /// A picture's three planes (I420), each with its rows so many bytes apart.
    #[derive(Clone, Copy)]
    pub struct H264Picture<'a> {
        pub y: &'a [u8],
        pub u: &'a [u8],
        pub v: &'a [u8],
        pub stride_y: usize,
        pub stride_u: usize,
        pub stride_v: usize,
    }

    /// What became of a picture.
    #[derive(Debug)]
    pub enum H264Outcome {
        Coded,
        CodedKeyFrame,
        /// Left out, to keep to the bitrate.
        Skipped,
        /// Nothing comes from this encoder any more.
        Lost,
    }

    extern "Rust" {
        type H264EncoderWrapper;

        fn open_own_h264(wanted: &H264Wanted) -> Box<H264EncoderWrapper>;
        fn is_open(self: &H264EncoderWrapper) -> bool;
        fn set_rates(self: &mut H264EncoderWrapper, bps: u32, fps: f64);
        fn encode(
            self: &mut H264EncoderWrapper,
            picture: &H264Picture,
            key_frame: bool,
        ) -> H264Outcome;
        fn coded(self: &H264EncoderWrapper) -> &[u8];
        fn owes_ms(self: &H264EncoderWrapper) -> u32;
        fn say_own_h264(what: &str);
    }

    unsafe extern "C++" {
        include!("livekit/own_h264.h");
    }
}

pub use ffi::{H264Outcome, H264Picture, H264Wanted};

/// One open encoder. libwebrtc goes on with its own one from the picture that got
/// [`H264Outcome::Lost`] on.
pub trait H264Encoder: Send {
    /// How long the line still takes for what it was given, as far as this encoder counts that.
    fn owes_ms(&self) -> u32 {
        0
    }
    /// From the next picture on: so many bits a second, for so many pictures a second as
    /// come in. 0 bits: nothing is to be sent.
    fn set_rates(&mut self, bps: u32, fps: f64);
    /// Encodes `picture` into `coded`, which is empty: with start codes, and a key frame with
    /// its parameter sets. A key frame that's asked for is never left out.
    fn encode(
        &mut self,
        picture: &H264Picture<'_>,
        key_frame: bool,
        coded: &mut Vec<u8>,
    ) -> H264Outcome;
}

/// Opens an encoder, or says that it can't: then libwebrtc's own is used.
pub type OpenH264Encoder = fn(&H264Wanted) -> Option<Box<dyn H264Encoder>>;

static OPEN: OnceLock<OpenH264Encoder> = OnceLock::new();

/// From now on `open` is asked whenever a shared screen is to be encoded in H.264. Only the
/// first of these counts.
pub fn use_own_h264(open: OpenH264Encoder) {
    let _ = OPEN.set(open);
}

pub struct H264EncoderWrapper {
    encoder: Option<Box<dyn H264Encoder>>,
    coded: Vec<u8>,
}

/// What `of` says; `None` if it panicked, which must not unwind into C++.
fn caught<T>(of: impl FnOnce() -> T) -> Option<T> {
    let said = panic::catch_unwind(AssertUnwindSafe(of));
    if said.is_err() {
        log::error!("the application's own encoder panicked; it isn't used any more");
    }
    said.ok()
}

/// A line in the log from C++, where a refusal would else be silent.
fn say_own_h264(what: &str) {
    log::info!("{what}");
}

fn open_own_h264(wanted: &H264Wanted) -> Box<H264EncoderWrapper> {
    let encoder = OPEN.get().and_then(|open| caught(|| open(wanted)).flatten());
    Box::new(H264EncoderWrapper { encoder, coded: Vec::new() })
}

impl H264EncoderWrapper {
    fn is_open(&self) -> bool {
        self.encoder.is_some()
    }

    fn set_rates(&mut self, bps: u32, fps: f64) {
        if let Some(encoder) = &mut self.encoder {
            if caught(|| encoder.set_rates(bps, fps)).is_none() {
                self.encoder = None;
            }
        }
    }

    fn encode(&mut self, picture: &H264Picture<'_>, key_frame: bool) -> H264Outcome {
        self.coded.clear();
        let (encoder, coded) = (&mut self.encoder, &mut self.coded);
        let outcome = encoder
            .as_mut()
            .and_then(|encoder| caught(|| encoder.encode(picture, key_frame, coded)))
            .unwrap_or(H264Outcome::Lost);
        if outcome == H264Outcome::Lost {
            self.encoder = None;
        }
        outcome
    }

    fn owes_ms(&self) -> u32 {
        self.encoder.as_ref().and_then(|encoder| caught(|| encoder.owes_ms())).unwrap_or(0)
    }

    fn coded(&self) -> &[u8] {
        &self.coded
    }
}
