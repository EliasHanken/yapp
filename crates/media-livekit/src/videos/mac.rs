//! Decoding a video with AVFoundation (macOS): pictures as the `CVPixelBuffer`s GPUI's
//! `surface` draws, and sound as samples. The system decodes in a sandboxed process of its
//! own.

#![allow(unsafe_code)]
// Objective-C APIs; each block says why it is sound.
// The ways to load a track without waiting are for the main thread; this one may wait.
#![allow(deprecated)]

use std::path::Path;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread as _, Message as _};
use objc2_av_foundation::{
    AVAssetReader, AVAssetReaderOutput, AVAssetReaderStatus, AVAssetReaderTrackOutput,
    AVAssetReaderVideoCompositionOutput, AVAssetReferenceRestrictions, AVAssetTrack,
    AVMediaCharacteristicContainsHDRVideo, AVMediaTypeAudio, AVMediaTypeVideo, AVURLAsset,
    AVURLAssetReferenceRestrictionsKey, AVVideoColorPrimaries_ITU_R_709_2,
    AVVideoColorPrimariesKey, AVVideoColorPropertiesKey, AVVideoComposition,
    AVVideoTransferFunction_ITU_R_709_2, AVVideoTransferFunctionKey,
    AVVideoYCbCrMatrix_ITU_R_601_4, AVVideoYCbCrMatrixKey,
};
use objc2_avf_audio::{
    AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey,
    AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey, AVSampleRateKey,
};
use objc2_core_foundation::CFString;
use objc2_core_media::{CMTime, CMTimeFlags, CMTimeRange, kCMTimePositiveInfinity};
use objc2_core_video::{
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL};
use yapp_client_core::call::{Picture, ShareFrame};
use yapp_video_file::{LONG_SIDE, SHORT_SIDE};

use super::{Decoder, Frame, Refused, Sound, Wanted};
use crate::share::PixelBuffer;

type Settings = NSDictionary<NSString, AnyObject>;

/// Counts of time finer than a sample's length.
const TIMESCALE: i32 = 90_000;
/// The four letters of plain samples.
const PLAIN_SAMPLES: u32 = u32::from_be_bytes(*b"lpcm");
/// Two samples of 32 bits.
const SOUND_FRAME: usize = 8;

/// A video's file being read.
pub(super) struct Reader {
    reader: Retained<AVAssetReader>,
    pictures: Retained<AVAssetReaderOutput>,
    sound: Option<Retained<AVAssetReaderOutput>>,
    size: (u32, u32),
}

impl Reader {
    pub(super) fn open(file: &Path, wanted: Wanted) -> Result<Reader, Refused> {
        autoreleasepool(|_| open(file, wanted))
    }

    /// Why there's nothing more: an error, or `Ok` at the end.
    fn end(&self) -> Result<(), Refused> {
        // SAFETY: asked on the thread that reads, as all of this is.
        match unsafe { self.reader.status() } {
            AVAssetReaderStatus::Failed => Err(Refused::Damaged(why(&self.reader))),
            _ => Ok(()),
        }
    }

    fn next_frame(&self) -> Result<Option<Frame>, Refused> {
        loop {
            // SAFETY: the reader has started and this is one of its outputs.
            let Some(sample) = (unsafe { self.pictures.copyNextSampleBuffer() }) else {
                return self.end().map(|()| None);
            };
            // SAFETY: a sample buffer we own.
            let (at, image) = unsafe { (sample.presentation_time_stamp(), sample.image_buffer()) };
            // Some samples say only that there's a gap.
            let Some(image) = image else { continue };
            let size = (
                CVPixelBufferGetWidth(&image),
                CVPixelBufferGetHeight(&image),
            );
            let (width, height) = self.size;
            if size != (width as usize, height as usize) {
                return Err(Refused::Damaged("a picture of another size".into()));
            }
            return Ok(Some(Frame {
                at: seconds(at),
                picture: ShareFrame {
                    width,
                    height,
                    picture: Picture::Native(Arc::new(PixelBuffer::new(image))),
                },
            }));
        }
    }

    fn next_sound(&self) -> Result<Option<Sound>, Refused> {
        let Some(output) = &self.sound else {
            return Ok(None);
        };
        loop {
            // SAFETY: as for the pictures.
            let Some(sample) = (unsafe { output.copyNextSampleBuffer() }) else {
                return self.end().map(|()| None);
            };
            // SAFETY: a sample buffer we own.
            let (at, data) = unsafe { (sample.presentation_time_stamp(), sample.data_buffer()) };
            let Some(data) = data else { continue };
            // SAFETY: as above; a block buffer knows its own length.
            let length = unsafe { data.data_length() } / SOUND_FRAME * SOUND_FRAME;
            if length == 0 {
                continue;
            }
            let mut samples = vec![0.0_f32; length / 4];
            let to = NonNull::from(samples.as_mut_slice()).cast();
            // SAFETY: `samples` has room for `length` bytes, any of which make a float, and
            // the buffer holds as many.
            let copied = unsafe { data.copy_data_bytes(0, length, to) };
            if copied != 0 {
                return Err(Refused::Damaged(format!(
                    "no sound could be read ({copied})"
                )));
            }
            return Ok(Some(Sound {
                at: seconds(at),
                samples,
            }));
        }
    }
}

impl Decoder for Reader {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        autoreleasepool(|_| self.next_frame())
    }

    fn sound(&mut self) -> Result<Option<Sound>, Refused> {
        autoreleasepool(|_| self.next_sound())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: stops the decoding under way; what it handed out stays ours.
        unsafe { self.reader.cancelReading() };
    }
}

/// `None` in a system constant means a macOS that doesn't have it.
fn key(name: Option<&'static NSString>) -> Result<&'static NSString, Refused> {
    name.ok_or_else(|| Refused::Here("this macOS is too old".into()))
}

fn open(file: &Path, wanted: Wanted) -> Result<Reader, Refused> {
    let here = |why: &str| Refused::Here(why.to_owned());
    let path = file
        .to_str()
        .ok_or_else(|| here("its path can't be read"))?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    // Nothing a file points at outside itself is opened. Our reader refuses such a file
    // already.
    let closed = number(AVAssetReferenceRestrictions::ForbidAll.0 as u32);
    // SAFETY: a constant of the framework.
    let restrictions = unsafe { AVURLAssetReferenceRestrictionsKey };
    let options = settings(&[(restrictions, closed)]);
    // SAFETY: the option's value is a number, as its key asks.
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, Some(&options)) };
    // SAFETY: constants of the framework.
    let (video, audio) = unsafe { (AVMediaTypeVideo, AVMediaTypeAudio) };
    // SAFETY: a file on this computer; this thread may wait for it.
    let track = unsafe { asset.tracksWithMediaType(key(video)?) }.firstObject();
    let track = track.ok_or_else(|| Refused::Damaged("no pictures".into()))?;
    // SAFETY: asks about a track of a live asset.
    if !unsafe { track.isDecodable() } {
        return Err(here("nothing here decodes it"));
    }
    // SAFETY: a live asset, and a new reader.
    let reader = unsafe { AVAssetReader::initWithAsset_error(AVAssetReader::alloc(), &asset) }
        .map_err(|e| Refused::Damaged(e.localizedDescription().to_string()))?;

    let pictures = pictures(&asset, &track, wanted)?;
    add(&reader, &pictures)?;
    let sound = match wanted.rate {
        Some(rate) => {
            // SAFETY: as for the pictures.
            let track = unsafe { asset.tracksWithMediaType(key(audio)?) }.firstObject();
            track.map(|track| sound(&track, rate)).transpose()?
        }
        None => None,
    };
    if let Some(sound) = &sound {
        add(&reader, sound)?;
    }
    if !wanted.from.is_zero() {
        // SAFETY: times made here, set before reading starts.
        unsafe {
            let from = CMTime::with_seconds(wanted.from.as_secs_f64(), TIMESCALE);
            reader.setTimeRange(CMTimeRange::new(from, kCMTimePositiveInfinity));
        }
    }
    // SAFETY: everything is set up, and it's started once.
    if !unsafe { reader.startReading() } {
        return Err(Refused::Damaged(why(&reader)));
    }
    Ok(Reader {
        reader,
        pictures,
        sound,
        size: (wanted.width, wanted.height),
    })
}

fn add(reader: &AVAssetReader, output: &AVAssetReaderOutput) -> Result<(), Refused> {
    // SAFETY: an output made for a track of the reader's asset, before reading starts.
    unsafe {
        output.setAlwaysCopiesSampleData(false);
        if !reader.canAddOutput(output) {
            return Err(Refused::Here("its decoder can't be used".into()));
        }
        reader.addOutput(output);
    }
    Ok(())
}

/// The pictures as GPUI's `surface` draws them: 8 bits, full range, and in the colours of
/// BT.601, which its shader reads whatever a buffer says.
fn pictures(
    asset: &AVURLAsset,
    track: &AVAssetTrack,
    wanted: Wanted,
) -> Result<Retained<AVAssetReaderOutput>, Refused> {
    // SAFETY: constants of the frameworks.
    let (primaries, transfer, matrix, colours) = unsafe {
        (
            (AVVideoColorPrimariesKey, AVVideoColorPrimaries_ITU_R_709_2),
            (
                AVVideoTransferFunctionKey,
                AVVideoTransferFunction_ITU_R_709_2,
            ),
            (AVVideoYCbCrMatrixKey, AVVideoYCbCrMatrix_ITU_R_601_4),
            AVVideoColorPropertiesKey,
        )
    };
    let mut bt601 = Vec::new();
    for (name, value) in [primaries, transfer, matrix] {
        bt601.push((key(name)?, object(key(value)?.retain())));
    }
    // SAFETY: constants of the framework.
    let (format, surface, width, height) = unsafe {
        (
            kCVPixelBufferPixelFormatTypeKey,
            kCVPixelBufferIOSurfacePropertiesKey,
            kCVPixelBufferWidthKey,
            kCVPixelBufferHeightKey,
        )
    };
    let names = [format, surface, width, height].map(string);
    let asked = settings(&[
        (
            &names[0],
            number(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange),
        ),
        (&names[1], object(settings(&[]))),
        (&names[2], number(wanted.width)),
        (&names[3], number(wanted.height)),
        (key(colours)?, object(settings(&bt601))),
    ]);
    // SAFETY: the settings are the kinds of values their keys ask for, and the track is one
    // of the asset's.
    unsafe {
        if is_plain(track) {
            return Ok(Retained::into_super(
                AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                    track,
                    Some(&asked),
                ),
            ));
        }
        // Turned the right way up, and HDR brought down to what a window shows. It takes a
        // few times the work, so only where it's needed.
        let output = AVAssetReaderVideoCompositionOutput::assetReaderVideoCompositionOutputWithVideoTracks_videoSettings(
            &NSArray::from_slice(&[track]),
            Some(&asked),
        );
        let composition = AVVideoComposition::videoCompositionWithPropertiesOfAsset(asset);
        // What it draws before it's made as small as asked for.
        let size = composition.renderSize();
        if !can_be_drawn(size.width, size.height) || !goes_on(composition.frameDuration()) {
            return Err(Refused::Damaged(
                "its pictures can't be drawn as it says".into(),
            ));
        }
        output.setVideoComposition(Some(&composition));
        Ok(Retained::into_super(output))
    }
}

/// Whether a composition may be this large. AVFoundation raises an exception for one of
/// nothing, and nobody would catch it.
pub(super) fn can_be_drawn(width: f64, height: f64) -> bool {
    let (short, long) = (width.min(height), width.max(height));
    // Neither of these holds for what isn't a number.
    width >= 1.0 && height >= 1.0 && short <= SHORT_SIDE.into() && long <= LONG_SIDE.into()
}

/// Whether time goes on by `step`, from one of a composition's pictures to the next.
/// AVFoundation raises an exception for one that doesn't, too.
pub(super) fn goes_on(step: CMTime) -> bool {
    // Neither endless nor undecided.
    let a_number = step.flags.contains(CMTimeFlags::Valid)
        && !step.flags.intersects(CMTimeFlags::ImpliedValueFlagsMask);
    a_number && step.value > 0 && step.timescale > 0
}

/// Whether a track's pictures can be shown as they're decoded: upright, and not HDR.
fn is_plain(track: &AVAssetTrack) -> bool {
    // SAFETY: asks about a live track, with a constant of the framework.
    let (turn, hdr) = unsafe {
        (
            track.preferredTransform(),
            AVMediaCharacteristicContainsHDRVideo
                .is_some_and(|hdr| track.hasMediaCharacteristic(hdr)),
        )
    };
    !hdr && (turn.a, turn.b, turn.c, turn.d) == (1.0, 0.0, 0.0, 1.0)
}

/// The sound as left and right in turn, 32-bit floats, at the speakers' own rate.
fn sound(track: &AVAssetTrack, rate: u32) -> Result<Retained<AVAssetReaderOutput>, Refused> {
    // SAFETY: constants of the framework.
    let asked = unsafe {
        [
            (AVFormatIDKey, PLAIN_SAMPLES),
            (AVSampleRateKey, rate),
            (AVNumberOfChannelsKey, 2),
            (AVLinearPCMBitDepthKey, 32),
            (AVLinearPCMIsFloatKey, 1),
            (AVLinearPCMIsBigEndianKey, 0),
            (AVLinearPCMIsNonInterleaved, 0),
        ]
    };
    let mut pairs = Vec::new();
    for (name, value) in asked {
        pairs.push((key(name)?, number(value)));
    }
    // SAFETY: numbers, as every one of these keys asks for, and a live track.
    Ok(unsafe {
        Retained::into_super(
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                track,
                Some(&settings(&pairs)),
            ),
        )
    })
}

fn settings(pairs: &[(&NSString, Retained<AnyObject>)]) -> Retained<Settings> {
    let keys: Vec<&NSString> = pairs.iter().map(|(key, _)| *key).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|(_, value)| &**value).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn object<T: objc2::Message>(value: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an `AnyObject`.
    unsafe { Retained::cast_unchecked(value) }
}

fn number(n: u32) -> Retained<AnyObject> {
    object(NSNumber::new_u32(n))
}

fn string(name: &CFString) -> Retained<NSString> {
    NSString::from_str(&name.to_string())
}

/// Past the beginning: what's due before it is due at once.
fn seconds(time: CMTime) -> Duration {
    // SAFETY: arithmetic on a plain value.
    let seconds = unsafe { time.seconds() };
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

fn why(reader: &AVAssetReader) -> String {
    // SAFETY: asks a live reader for its error.
    match unsafe { reader.error() } {
        Some(e) => format!("{} ({})", e.localizedDescription(), e.code()),
        None => "no reason given".into(),
    }
}
