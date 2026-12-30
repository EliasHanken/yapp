//! Decoding a video with Media Foundation (Windows): pictures as BGRA, and sound as samples.
//! It runs in the decoder's own process only (`apart`), and holds one video in memory.
//!
//! Its functions are looked up as the camera's are: Windows N comes without them. HEVC needs
//! an add-on many computers lack.
#![allow(unsafe_code)] // Win32 and COM; each block says why it is sound.

use std::ffi::c_void;
use std::time::Duration;

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFByteStream, IMFMediaBuffer, IMFMediaType, IMFSourceReader,
    MF_BYTESTREAM_CONTENT_TYPE, MF_E_INVALIDMEDIATYPE, MF_MT_ALL_SAMPLES_INDEPENDENT,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_DISABLE_DXVA, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MFAudioFormat_Float, MFMediaType_Audio, MFMediaType_Video,
    MFVideoFormat_H264, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, PROPVARIANT};
use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
use windows::core::{GUID, HRESULT, Interface as _, Result, s, w};
use yapp_client_core::call::{Picture, ShareFrame};

use super::apart::shape::{PIXEL, TICK, pixel_shape, since_start, top_down};
use super::{Decoder, Frame, Refused, Sound, Wanted};
use crate::capture::win_camera::media_foundation::{MediaFoundation, created, function, library};

/// A stream as the reader counts them.
const PICTURES: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Two samples of 32 bits.
const SOUND_FRAME: usize = 8;
/// The profiles of H.264 that keep more than 8 bits, or a colour for more than every two by two
/// pixels. Windows' decoder takes such a file and then fails at its first picture, or has none.
const NOT_IN_WINDOWS: [u32; 4] = [44, 110, 122, 244];

type StreamOver = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
type ReaderOver = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

/// A video being read.
struct Reader {
    /// Let go of before Media Foundation is.
    reader: IMFSourceReader,
    wanted: Wanted,
    /// The first picture from there on, while the one before it is handed out.
    waiting: Option<Decoded>,
    _media_foundation: MediaFoundation,
}

/// Opens the video that is `file`, all of it. Its pictures begin with the one that's there
/// where it's wanted from, its sound somewhat before. Whoever asks leaves out the rest.
pub(super) fn open(file: &[u8], wanted: Wanted) -> std::result::Result<Box<dyn Decoder>, Refused> {
    Ok(Box::new(read(file, wanted)?))
}

fn read(file: &[u8], wanted: Wanted) -> std::result::Result<Reader, Refused> {
    let here = |what: &str, e: &dyn std::fmt::Display| Refused::Here(format!("{what}: {e}"));
    let media_foundation = MediaFoundation::start().map_err(|e| Refused::Here(e.to_string()))?;
    let reader =
        reader(&media_foundation, file).map_err(|e| Refused::Damaged(format!("no reader: {e}")))?;
    // SAFETY: a live reader; the streams are named by constants of its own.
    unsafe {
        let none = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        (reader.SetStreamSelection(none, false))
            .and_then(|()| reader.SetStreamSelection(PICTURES, true))
            .map_err(|e| Refused::Damaged(format!("no pictures: {e}")))?;
    }
    // Without a decoder for it this is what's refused.
    pictures(&media_foundation, &reader, wanted).map_err(|e| here("its pictures", &e))?;
    if let Some(rate) = wanted.rate {
        sound(&media_foundation, &reader, rate).map_err(|e| here("its sound", &e))?;
    }
    let reader = Reader {
        reader,
        wanted,
        waiting: None,
        _media_foundation: media_foundation,
    };
    reader
        .check()
        .and_then(|()| reader.go_to(wanted.from))
        .map_err(damaged)?;
    Ok(reader)
}

fn damaged(e: windows::core::Error) -> Refused {
    match e.code() {
        // Said of a sound HEVC video too, one that keeps its colours in a way only some decoders
        // know.
        MF_E_INVALIDMEDIATYPE => Refused::Here(e.to_string()),
        _ => Refused::Damaged(e.to_string()),
    }
}

/// A reader for `file`, which nothing but memory is opened for.
fn reader(media_foundation: &MediaFoundation, file: &[u8]) -> Result<IMFSourceReader> {
    // SAFETY: each has the signature Microsoft documents for that name.
    let (stream_over, reader_over) = unsafe {
        let stream: StreamOver = function(
            library(w!("mfplat.dll"))?,
            s!("MFCreateMFByteStreamOnStream"),
        )?;
        let reader: ReaderOver = function(
            library(w!("mfreadwrite.dll"))?,
            s!("MFCreateSourceReaderFromByteStream"),
        )?;
        (stream, reader)
    };
    let memory = in_memory(file)?;
    // SAFETY: a live stream, and somewhere to put the new one.
    let stream: IMFByteStream = created(|out| unsafe { stream_over(memory.as_raw(), out) })?;
    // Which of Windows' readers is to have it, whatever the bytes look like.
    let named: IMFAttributes = stream.cast()?;
    let settings = media_foundation.attributes()?;
    // SAFETY: attributes that take values of these kinds.
    unsafe {
        named.SetString(&MF_BYTESTREAM_CONTENT_TYPE, w!("video/mp4"))?;
        // Has it make pictures of the size and in the colours asked for...
        settings.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        // ...and never with the graphics card, whose driver would then see them.
        settings.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 1)?;
    }
    // SAFETY: a live stream and live attributes, and somewhere to put the reader.
    created(|out| unsafe { reader_over(stream.as_raw(), settings.as_raw(), out) })
}

fn in_memory(file: &[u8]) -> Result<IStream> {
    // SAFETY: memory of the stream's own, let go of with it; and `file` has as many bytes as
    // each piece says.
    unsafe {
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        stream.SetSize(file.len() as u64)?;
        for piece in file.chunks(1 << 20) {
            let mut written = 0;
            let length = piece.len() as u32;
            (stream.Write(piece.as_ptr().cast(), length, Some(&mut written))).ok()?;
            if written != length {
                return Err(windows::core::Error::empty());
            }
        }
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        Ok(stream)
    }
}

/// Two numbers in one, as sizes and shapes are given.
fn both(first: u32, second: u32) -> u64 {
    u64::from(first) << 32 | u64::from(second)
}

fn split(both: u64) -> (u32, u32) {
    ((both >> 32) as u32, both as u32)
}

/// Pictures in BGRA and in the size `wanted`, the topmost row first.
fn pictures(
    media_foundation: &MediaFoundation,
    reader: &IMFSourceReader,
    wanted: Wanted,
) -> Result<()> {
    // SAFETY: live objects, and keys with the kinds of values they're documented to have.
    unsafe {
        let encoded = reader.GetNativeMediaType(PICTURES, 0)?;
        let profile = encoded.GetUINT32(&MF_MT_MPEG2_PROFILE);
        if encoded.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_H264
            && profile.is_ok_and(|profile| NOT_IN_WINDOWS.contains(&profile))
        {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        let size = split(encoded.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let pixels = encoded.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO);
        let pixels = pixels.map_or((1, 1), split);
        // It keeps their shape, and would put bars beside them if this one's were another.
        let shape = pixel_shape(size, pixels, (wanted.width, wanted.height));
        let kind = media_foundation.media_type()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, both(wanted.width, wanted.height))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(shape.0, shape.1))?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT32(&MF_MT_DEFAULT_STRIDE, wanted.width * PIXEL as u32)?;
        kind.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        reader.SetCurrentMediaType(PICTURES, None, &kind)
    }
}

/// Sound as left and right in turn, 32-bit floats, at `rate`.
fn sound(media_foundation: &MediaFoundation, reader: &IMFSourceReader, rate: u32) -> Result<()> {
    let frame = SOUND_FRAME as u32;
    // SAFETY: as for the pictures.
    unsafe {
        let kind = media_foundation.media_type()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, frame)?;
        kind.SetUINT32(
            &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
            rate.saturating_mul(frame),
        )?;
        kind.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        reader.SetStreamSelection(SOUND, true)?;
        reader.SetCurrentMediaType(SOUND, None, &kind)
    }
}

/// Something Media Foundation decoded: when it's due, before the beginning too, and its bytes.
type Decoded = (i64, IMFMediaBuffer);

impl Reader {
    /// That what comes is what was asked for: some of it could be changed on the way.
    fn check(&self) -> Result<()> {
        let wrong = || windows::core::Error::empty();
        // SAFETY: as for the pictures.
        unsafe {
            let kind = self.reader.GetCurrentMediaType(PICTURES)?;
            let size = split(kind.GetUINT64(&MF_MT_FRAME_SIZE)?);
            if size != (self.wanted.width, self.wanted.height)
                || kind.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_RGB32
            {
                return Err(wrong());
            }
            if let Some(rate) = self.wanted.rate {
                let kind = self.reader.GetCurrentMediaType(SOUND)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? != MFAudioFormat_Float
                    || kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? != 2
                    || kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? != rate
                {
                    return Err(wrong());
                }
            }
        }
        Ok(())
    }

    /// Whether its pictures come with the lowest row first.
    fn is_bottom_up(&self) -> Result<bool> {
        // SAFETY: as for the pictures. The number is a signed one, kept as if it weren't.
        unsafe {
            let kind: IMFMediaType = self.reader.GetCurrentMediaType(PICTURES)?;
            let row = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE);
            Ok(row.is_ok_and(|row| (row as i32) < 0))
        }
    }

    /// To the last picture before `from` that needs no other, or there already.
    fn go_to(&self, from: Duration) -> Result<()> {
        if from.is_zero() {
            return Ok(());
        }
        let ticks = (from.as_nanos() / TICK) as i64;
        // SAFETY: a live reader, a time in the usual count, and a number for it.
        unsafe { (self.reader).SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(ticks)) }
    }

    /// The next picture. Of those on the way there from one that needs no other, which can be
    /// hundreds, only the last: it may be there still.
    fn picture(&mut self) -> Result<Option<Decoded>> {
        if let Some(waiting) = self.waiting.take() {
            return Ok(Some(waiting));
        }
        let mut before = None;
        while let Some(picture) = self.next(PICTURES)? {
            if since_start(picture.0) >= self.wanted.from {
                if before.is_none() {
                    return Ok(Some(picture));
                }
                self.waiting = Some(picture);
                break;
            }
            before = Some(picture);
        }
        Ok(before)
    }

    /// The next of `stream`; `None` once there's no more.
    fn next(&self, stream: u32) -> Result<Option<Decoded>> {
        loop {
            let (mut flags, mut ticks, mut sample) = (0, 0, None);
            // SAFETY: a live reader, which waits for what it reads, and places for its
            // answers.
            unsafe {
                self.reader.ReadSample(
                    stream,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut ticks),
                    Some(&mut sample),
                )?;
            }
            let is = |flag: i32| flags & flag as u32 != 0;
            if is(MF_SOURCE_READERF_ERROR.0) {
                return Err(windows::core::Error::empty());
            }
            if is(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) {
                self.check()?;
            }
            if let Some(sample) = sample {
                // SAFETY: a sample of ours.
                let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
                return Ok(Some((ticks, buffer)));
            }
            if is(MF_SOURCE_READERF_ENDOFSTREAM.0) {
                return Ok(None);
            }
            // Only that there's a gap.
        }
    }
}

/// What `read` makes of the bytes in `buffer`.
fn bytes_of<T>(buffer: &IMFMediaBuffer, read: impl FnOnce(&[u8]) -> T) -> Result<T> {
    let (mut begin, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: a live buffer; until it's unlocked, as many bytes as it says are there to read.
    unsafe {
        buffer.Lock(&mut begin, None, Some(&mut length))?;
        let bytes = match begin.is_null() {
            true => &[],
            false => std::slice::from_raw_parts(begin, length as usize),
        };
        let made = read(bytes);
        buffer.Unlock()?;
        Ok(made)
    }
}

/// Left and right in turn, as many as are whole.
fn samples(bytes: &[u8]) -> Vec<f32> {
    let whole = bytes.len() / SOUND_FRAME * SOUND_FRAME;
    let (samples, _) = bytes[..whole].as_chunks::<4>();
    samples.iter().map(|s| f32::from_le_bytes(*s)).collect()
}

impl Decoder for Reader {
    fn frame(&mut self) -> std::result::Result<Option<Frame>, Refused> {
        let Some((ticks, buffer)) = self.picture().map_err(damaged)? else {
            return Ok(None);
        };
        let (width, height) = (self.wanted.width, self.wanted.height);
        let bottom_up = self.is_bottom_up().map_err(damaged)?;
        let pixels = bytes_of(&buffer, |bytes| top_down(bytes, width, height, bottom_up));
        let pixels = pixels.map_err(damaged)?;
        let pixels = pixels.ok_or_else(|| Refused::Damaged("too small a picture".into()))?;
        Ok(Some(Frame {
            at: since_start(ticks),
            picture: ShareFrame {
                width,
                height,
                picture: Picture::Bgra(std::sync::Arc::new(pixels)),
            },
        }))
    }

    fn sound(&mut self) -> std::result::Result<Option<Sound>, Refused> {
        if self.wanted.rate.is_none() {
            return Ok(None);
        }
        let Some((ticks, buffer)) = self.next(SOUND).map_err(damaged)? else {
            return Ok(None);
        };
        Ok(Some(Sound {
            at: since_start(ticks),
            samples: bytes_of(&buffer, samples).map_err(damaged)?,
        }))
    }

    fn goes_on(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::path::Path;

    use super::*;
    use crate::videos::Prepared;

    const RATE: u32 = 44_100;

    /// The same bytes `name` has as a file, as our own reader writes them.
    fn written(name: &str) -> Vec<u8> {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/videos");
        let video = Prepared::new(&fixtures.join(name)).expect("prepared");
        std::fs::read(&video.file).expect("read")
    }

    /// As HEVC on the many computers without the add-on for it. Some have it, so the file says
    /// it's of a kind that nothing decodes.
    #[test]
    fn a_video_without_a_decoder_isnt_called_damaged() {
        let mut file = written("hdr.mov");
        let at = file.windows(4).position(|name| name == b"hvc1");
        file[at.expect("its kind")..][..4].copy_from_slice(b"none");
        let wanted = Wanted {
            from: Duration::ZERO,
            width: 192,
            height: 128,
            rate: None,
        };
        let refused = read(&file, wanted).err();
        assert!(matches!(refused, Some(Refused::Here(_))), "{refused:?}");
    }

    /// The times Windows gives, as they are. Microsoft doesn't say whether they follow a
    /// file's edit list, and versions of Windows differ in it, so it's not left in. Whoever
    /// looks into that next finds them in the log, passed or not. Those without edits are in
    /// `apart/cutting/tests.rs`.
    #[test]
    fn what_windows_says_of_times() {
        for name in ["halves.mp4", "lead-in.mov"] {
            let plain = written(name);
            let mut without = plain.clone();
            let mut later = plain.clone();
            for at in 0..plain.len() - 24 {
                match &plain[at..at + 4] {
                    // A part nobody reads.
                    b"edts" => without[at..at + 4].copy_from_slice(b"free"),
                    // It begins 0x1000 further in: 0.27 s for pictures, less for sound.
                    b"elst" => later[at + 18] += 0x10,
                    _ => {}
                }
            }
            for (what, file) in [("", plain), (", no edits", without), (", cut", later)] {
                for from in [0, 300] {
                    let said = says(&file, Duration::from_millis(from));
                    // Not `println`, which is kept back when a test passes.
                    let _ = writeln!(std::io::stderr(), "{name}{what}, from {from} ms: {said}");
                }
            }
        }
    }

    /// When its first pictures and stretches of sound are due, in ticks, each stretch with
    /// its samples; and at which sample the tone begins.
    fn says(file: &[u8], from: Duration) -> String {
        let wanted = Wanted {
            from,
            width: 192,
            height: 128,
            rate: Some(RATE),
        };
        let reader = match read(file, wanted) {
            Ok(reader) => reader,
            Err(refused) => return refused.to_string(),
        };
        let mut pictures = Vec::new();
        while let Ok(Some((ticks, _))) = reader.next(PICTURES) {
            pictures.push(ticks);
        }
        let (mut stretches, mut before, mut tone) = (Vec::new(), 0, None);
        while let Ok(Some((ticks, buffer))) = reader.next(SOUND) {
            let samples = bytes_of(&buffer, samples).expect("sound");
            let loud = samples.iter().position(|s| s.abs() > 0.02);
            tone = tone.or(loud.map(|at| before + at / 2));
            before += samples.len() / 2;
            stretches.push((ticks, samples.len() / 2));
        }
        format!(
            "{} pictures {:?}, {} stretches {:?}, {before} samples, tone at {tone:?}",
            pictures.len(),
            &pictures[..pictures.len().min(6)],
            stretches.len(),
            &stretches[..stretches.len().min(10)],
        )
    }
}
