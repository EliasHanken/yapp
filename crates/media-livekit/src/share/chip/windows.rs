//! Windows' own way to a graphics chip's H.264 encoder: Media Foundation (#1023). One picture in,
//! one coded picture out, and a key frame or another bitrate when asked.
//!
//! Its settings came out best in the trial on GeForce and Radeon: an even bitrate; no picture
//! finer than [`FINEST`], or GeForce spends the whole rate on a screen where nothing moves; and
//! room for two pictures, or a new page comes as one of 270 KB.
//!
//! "N" editions of Windows come without Media Foundation, so its functions are looked up as the
//! camera's are (`capture::win_camera::media_foundation`).
#![allow(unsafe_code)] // COM; each block says why it is sound.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use livekit::webrtc::native::own_h264::H264Wanted;
use windows::Win32::Foundation::{E_FAIL, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
    CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVEncVideoMinQP,
    CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate, IMFDXGIDeviceManager, IMFMediaBuffer,
    IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFShutdown, IMFTransform,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformDrainComplete, METransformHaveOutput,
    METransformNeedInput, MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_LOW_LATENCY,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC_UNLOCK, MFMediaType_Video, MFSampleExtension_CleanPoint,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_ConstrainedBase,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, HRESULT, Interface, Result, s, w};

use super::bytes::without_filling;
use super::worker::Chip;
use crate::capture::win_camera::media_foundation::{MediaFoundation, created, function, library};

/// The least QP, H.264's measure of how coarse a picture is.
const FINEST: u32 = 18;
/// Textures that pictures are copied to by turns: the chip may still read the last ones.
const TEXTURES: usize = 8;
/// How long the chip has to finish, before it's let go of all the same.
const FINISHING_TAKES: Duration = Duration::from_secs(2);

/// What is needed of Media Foundation besides what the camera needs, with the signatures
/// Microsoft documents. Interfaces go in and out as raw pointers; those coming out carry a
/// reference for us.
struct Functions {
    enum_transforms: unsafe extern "system" fn(
        GUID,
        u32,
        *const MFT_REGISTER_TYPE_INFO,
        *const MFT_REGISTER_TYPE_INFO,
        *mut c_void,
        *mut *mut *mut c_void,
        *mut u32,
    ) -> HRESULT,
    create_device_manager: unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT,
    create_sample: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    create_memory_buffer: unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT,
    create_surface_buffer: unsafe extern "system" fn(
        *const GUID,
        *mut c_void,
        u32,
        windows::core::BOOL,
        *mut *mut c_void,
    ) -> HRESULT,
}

impl Functions {
    fn look_up() -> Result<Functions> {
        let platform = library(w!("mfplat.dll"))?;
        // SAFETY: each field has the signature Microsoft documents for that name.
        unsafe {
            Ok(Functions {
                enum_transforms: function(platform, s!("MFTEnum2"))?,
                create_device_manager: function(platform, s!("MFCreateDXGIDeviceManager"))?,
                create_sample: function(platform, s!("MFCreateSample"))?,
                create_memory_buffer: function(platform, s!("MFCreateMemoryBuffer"))?,
                create_surface_buffer: function(platform, s!("MFCreateDXGISurfaceBuffer"))?,
            })
        }
    }

    fn sample(&self, holds: &IMFMediaBuffer) -> Result<IMFSample> {
        // SAFETY: somewhere to put the sample, and then a valid buffer to hold.
        unsafe {
            let sample: IMFSample = created(|sample| (self.create_sample)(sample))?;
            sample.AddBuffer(holds)?;
            Ok(sample)
        }
    }
}

/// A graphics chip, as Windows lists it.
pub(super) struct Adapter {
    adapter: IDXGIAdapter1,
    pub(super) name: String,
    /// Who made it, by its PCI number.
    pub(super) maker: u32,
    luid: LUID,
}

/// The graphics chips there are, that of the main screen first.
pub(super) fn adapters() -> Result<Vec<Adapter>> {
    // SAFETY: documented calls without arguments to keep valid.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let listed = (0..).map_while(|n| factory.EnumAdapters1(n).ok());
        let described = listed.filter_map(|adapter| {
            let about = adapter.GetDesc1().ok()?;
            let name = String::from_utf16_lossy(&about.Description);
            Some(Adapter {
                adapter,
                name: name.trim_end_matches('\0').to_owned(),
                maker: about.VendorId,
                luid: about.AdapterLuid,
            })
        });
        Ok(described.collect())
    }
}

/// An open encoder. Used and dropped on the thread that opened it.
pub(super) struct Encoder {
    wanted: H264Wanted,
    functions: Functions,
    transform: IMFTransform,
    settings: ICodecAPI,
    events: IMFMediaEventGenerator,
    textures: Textures,
    /// Whether it brings the samples it puts its pictures in, and how large ours are to be.
    brings_samples: bool,
    sample_size: u32,
    /// Pictures it has asked for, and those it has ready.
    asks: u32,
    ready: u32,
    sent: i64,
    /// It said no to something: nothing more is asked of it. AMD's takes the whole program down
    /// when it's told to finish after it was lost.
    lost: bool,
    activate: IMFActivate,
    /// The last to go.
    _foundation: MediaFoundation,
}

/// Where pictures are on the chip.
struct Textures {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// The encoder has the device through it.
    _manager: IMFDXGIDeviceManager,
    all: Vec<ID3D11Texture2D>,
    next: usize,
}

impl Encoder {
    /// The one of `adapter`'s, for `wanted`. Nothing that fails here leaves anything open.
    pub(super) fn open(adapter: &Adapter, wanted: H264Wanted) -> Result<Encoder> {
        let foundation =
            MediaFoundation::start().map_err(|why| Error::new(E_FAIL, why.to_string()))?;
        let functions = Functions::look_up()?;
        let activate = first_encoder(&foundation, &functions, adapter.luid)?;
        // SAFETY: a valid activation object; what it makes is shut down in `shut_down`.
        let transform: IMFTransform = unsafe { activate.ActivateObject() }?;
        let opened = set_up(&foundation, &functions, adapter, &transform, wanted);
        let (settings, events, textures) = match opened {
            Ok(opened) => opened,
            Err(why) => {
                shut_down(&transform, &activate);
                return Err(why);
            }
        };
        let mut encoder = Encoder {
            wanted,
            functions,
            transform,
            settings,
            events,
            textures,
            brings_samples: false,
            sample_size: 0,
            asks: 0,
            ready: 0,
            sent: 0,
            lost: false,
            activate,
            _foundation: foundation,
        };
        let begun = encoder.begin();
        encoder.lost = begun.is_err();
        begun.map(|()| encoder)
    }

    fn begin(&mut self) -> Result<()> {
        // SAFETY: documented calls on a valid transform whose types are set.
        unsafe {
            let about = self.transform.GetOutputStreamInfo(0)?;
            let brings =
                MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
            self.brings_samples = about.dwFlags & brings as u32 != 0;
            self.sample_size = about.cbSize.max(1 << 20);
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
        }
    }

    /// As when the driver takes it away.
    #[cfg(test)]
    pub(super) fn lose(&self) {
        shut_down(&self.transform, &self.activate);
    }

    /// Waits for what it says next. Whoever can't wait for ever doesn't do so on this thread.
    fn listen(&mut self) -> Result<()> {
        // SAFETY: documented calls on valid objects.
        let kind = unsafe {
            let event = self
                .events
                .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            event.GetStatus()?.ok()?;
            event.GetType()?
        };
        self.heard(kind);
        Ok(())
    }

    fn heard(&mut self, kind: u32) {
        self.asks += u32::from(kind == METransformNeedInput.0 as u32);
        self.ready += u32::from(kind == METransformHaveOutput.0 as u32);
    }

    /// Hands it a picture, once it asks for one.
    fn send(&mut self, nv12: &[u8], key_frame: bool) -> Result<()> {
        let (width, height) = (self.wanted.width, self.wanted.height);
        let size = width * height * 3 / 2;
        if nv12.len() != size as usize {
            return Err(Error::new(E_FAIL, "a picture of another size"));
        }
        while self.asks == 0 {
            self.listen()?;
        }
        let texture = &self.textures.all[self.textures.next];
        self.textures.next = (self.textures.next + 1) % self.textures.all.len();
        // SAFETY: `nv12` has all the rows of the texture, `width` bytes apart, as checked above,
        // and is copied before the call returns. The rest are documented calls on valid objects.
        unsafe {
            let from = nv12.as_ptr().cast();
            (self.textures.context).UpdateSubresource(texture, 0, None, from, width, 0);
            let buffer: IMFMediaBuffer = created(|buffer| {
                let of = &ID3D11Texture2D::IID;
                (self.functions.create_surface_buffer)(
                    of,
                    texture.as_raw(),
                    0,
                    false.into(),
                    buffer,
                )
            })?;
            buffer.SetCurrentLength(size)?;
            let sample = self.functions.sample(&buffer)?;
            let long = 10_000_000 / i64::from(self.wanted.fps);
            sample.SetSampleTime(self.sent * long)?;
            sample.SetSampleDuration(long)?;
            if key_frame {
                self.set(&CODECAPI_AVEncVideoForceKeyFrame, 1_u32)?;
            }
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        self.asks -= 1;
        self.sent += 1;
        Ok(())
    }

    /// Appends the next picture it has ready to `coded`. Returns whether it's a key frame.
    fn take(&mut self, coded: &mut Vec<u8>) -> Result<bool> {
        loop {
            while self.ready == 0 {
                self.listen()?;
            }
            self.ready -= 1;
            let ours = match self.brings_samples {
                true => None,
                false => Some(self.empty_sample()?),
            };
            let mut out = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(ours),
                ..Default::default()
            }];
            // SAFETY: one output for the one stream, valid for the call. What it leaves in
            // there has a reference for us, and is let go of once.
            let (done, sample) = unsafe {
                let done = self.transform.ProcessOutput(0, &mut out, &mut 0);
                let [out] = out;
                drop(ManuallyDrop::into_inner(out.pEvents));
                (done, ManuallyDrop::into_inner(out.pSample))
            };
            match done {
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    // SAFETY: documented calls on a valid transform, to take the type it offers.
                    unsafe {
                        let offered = self.transform.GetOutputAvailableType(0, 0)?;
                        self.transform.SetOutputType(0, &offered, 0)?;
                    }
                    continue;
                }
                done => done?,
            }
            let sample = sample.ok_or_else(|| Error::new(E_FAIL, "no picture came"))?;
            return read(&sample, coded);
        }
    }

    fn empty_sample(&self) -> Result<IMFSample> {
        // SAFETY: somewhere to put the buffer.
        let buffer = created(|buffer| unsafe {
            (self.functions.create_memory_buffer)(self.sample_size, buffer)
        })?;
        self.functions.sample(&buffer)
    }

    fn set(&self, what: &GUID, to: impl Into<VARIANT>) -> Result<()> {
        // SAFETY: a valid value for the call, which copies it.
        unsafe { self.settings.SetValue(what, &to.into()) }
    }

    /// Lets it finish what it has, and waits until the chip has: a driver whose textures go while
    /// the chip reads them can fall over.
    fn finish(&mut self) -> Result<()> {
        let until = Instant::now() + FINISHING_TAKES;
        // SAFETY: documented calls on valid objects; `done` is a BOOL, as this kind of query
        // answers with, and valid for the call.
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            while Instant::now() < until {
                // None yet is an error too.
                let Ok(event) = self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                let kind = event.GetType()?;
                if kind == METransformDrainComplete.0 as u32 {
                    break;
                }
                self.heard(kind);
                if self.ready > 0 {
                    self.take(&mut Vec::new())?;
                }
            }
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0)?;
            let (chip, asked) = (
                &self.textures,
                D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                },
            );
            let mut query = None;
            chip.device.CreateQuery(&asked, Some(&mut query))?;
            let Some(query) = query else { return Ok(()) };
            chip.context.End(&query);
            chip.context.Flush();
            let mut done = windows::core::BOOL(0);
            while !done.as_bool() && Instant::now() < until {
                let size = size_of_val(&done) as u32;
                chip.context
                    .GetData(&query, Some((&raw mut done).cast()), size, 0)?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }
}

impl Chip for Encoder {
    type Error = Error;

    fn set_rate(&mut self, bps: u32) -> Result<()> {
        let set = self.set(&CODECAPI_AVEncCommonMeanBitRate, bps);
        self.lost |= set.is_err();
        set
    }

    fn encode(&mut self, nv12: &[u8], key_frame: bool, coded: &mut Vec<u8>) -> Result<bool> {
        let came = (self.send(nv12, key_frame)).and_then(|()| self.take(coded));
        self.lost |= came.is_err();
        came
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        if !self.lost
            && let Err(why) = self.finish()
        {
            tracing::info!(%why, "the chip's encoder didn't finish");
        }
        shut_down(&self.transform, &self.activate);
    }
}

/// The first H.264 encoder on the chip with this `luid`.
fn first_encoder(
    foundation: &MediaFoundation,
    functions: &Functions,
    luid: LUID,
) -> Result<IMFActivate> {
    let of = |subtype| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let (from, to) = (of(MFVideoFormat_NV12), of(MFVideoFormat_H264));
    let which = MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
    let here = foundation.attributes()?;
    let mut number = [0; 8];
    number[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
    number[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    // SAFETY: all that goes in is valid for the call; on success `found` is an array of `count`
    // activation objects, each with a reference for us, which we free.
    unsafe {
        here.SetBlob(&MFT_ENUM_ADAPTER_LUID, &number)?;
        (functions.enum_transforms)(
            MFT_CATEGORY_VIDEO_ENCODER,
            which.0 as u32,
            &from,
            &to,
            here.as_raw(),
            &mut found,
            &mut count,
        )
        .ok()?;
        let all: Vec<IMFActivate> = match found.is_null() {
            true => Vec::new(),
            false => std::slice::from_raw_parts(found, count as usize)
                .iter()
                .filter(|activate| !activate.is_null())
                .map(|activate| IMFActivate::from_raw(*activate))
                .collect(),
        };
        CoTaskMemFree(Some(found.cast_const().cast()));
        (all.into_iter().next()).ok_or_else(|| Error::new(E_FAIL, "no encoder for H.264"))
    }
}

/// Makes `transform` ready for `wanted`, with textures of `adapter`'s.
fn set_up(
    foundation: &MediaFoundation,
    functions: &Functions,
    adapter: &Adapter,
    transform: &IMFTransform,
    wanted: H264Wanted,
) -> Result<(ICodecAPI, IMFMediaEventGenerator, Textures)> {
    // SAFETY: documented calls on valid objects, in the order Microsoft gives for an encoder that
    // works on its own time: unlocked, given the device, set, and then told its types.
    unsafe {
        let attributes = transform.GetAttributes()?;
        attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        // Each of these two ways is known to one chip or another.
        let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
        let textures = Textures::new(functions, adapter, wanted)?;
        transform.ProcessMessage(
            MFT_MESSAGE_SET_D3D_MANAGER,
            textures._manager.as_raw() as usize,
        )?;

        let settings: ICodecAPI = transform.cast()?;
        let room = wanted.max_bps.max(wanted.start_bps) / wanted.fps / 8 * 2;
        let even = eAVEncCommonRateControlMode_CBR.0 as u32;
        for (name, key, to) in [
            (
                "rate control",
                &CODECAPI_AVEncCommonRateControlMode,
                VARIANT::from(even),
            ),
            ("least QP", &CODECAPI_AVEncVideoMinQP, VARIANT::from(FINEST)),
            ("room", &CODECAPI_AVEncCommonBufferSize, VARIANT::from(room)),
            (
                "bitrate",
                &CODECAPI_AVEncCommonMeanBitRate,
                VARIANT::from(wanted.start_bps),
            ),
            (
                "low latency",
                &CODECAPI_AVLowLatencyMode,
                VARIANT::from(true),
            ),
            (
                "B pictures",
                &CODECAPI_AVEncMPVDefaultBPictureCount,
                VARIANT::from(0_u32),
            ),
            // None by itself: one is large, and whoever needs one asks.
            (
                "key frames apart",
                &CODECAPI_AVEncMPVGOPSize,
                VARIANT::from(u32::MAX),
            ),
        ] {
            // No chip knows all of them.
            if let Err(why) = settings.SetValue(key, &to) {
                tracing::debug!(name, %why, "a setting the chip doesn't take");
            }
        }

        let coded = video_type(foundation, &MFVideoFormat_H264, wanted)?;
        coded.SetUINT32(&MF_MT_AVG_BITRATE, wanted.start_bps)?;
        // As the processor's, which everybody can watch.
        let profile = eAVEncH264VProfile_ConstrainedBase.0 as u32;
        coded.SetUINT32(&MF_MT_MPEG2_PROFILE, profile)?;
        transform.SetOutputType(0, &coded, 0)?;
        let drawn = video_type(foundation, &MFVideoFormat_NV12, wanted)?;
        drawn.SetUINT32(&MF_MT_DEFAULT_STRIDE, wanted.width)?;
        transform.SetInputType(0, &drawn, 0)?;
        Ok((settings, transform.cast()?, textures))
    }
}

fn video_type(
    foundation: &MediaFoundation,
    subtype: &GUID,
    wanted: H264Wanted,
) -> Result<IMFMediaType> {
    let both = |one: u32, other: u32| u64::from(one) << 32 | u64::from(other);
    let video = foundation.media_type()?;
    // SAFETY: documented calls on a valid media type.
    unsafe {
        video.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        video.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        video.SetUINT64(&MF_MT_FRAME_SIZE, both(wanted.width, wanted.height))?;
        video.SetUINT64(&MF_MT_FRAME_RATE, both(wanted.fps, 1))?;
        video.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(1, 1))?;
        video.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    }
    Ok(video)
}

impl Textures {
    fn new(functions: &Functions, adapter: &Adapter, wanted: H264Wanted) -> Result<Textures> {
        let missing = || Error::new(E_FAIL, "the graphics chip gave nothing");
        let like = D3D11_TEXTURE2D_DESC {
            Width: wanted.width,
            Height: wanted.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let (mut device, mut context) = (None, None);
        // SAFETY: documented calls, with somewhere to put what each makes. The encoder uses the
        // device from threads of its own, so the device is told to take turns first.
        unsafe {
            D3D11CreateDevice(
                &adapter.adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or_else(missing)?;
            let _ = (device.cast::<ID3D11Multithread>()?).SetMultithreadProtected(true);
            let mut token = 0;
            let manager: IMFDXGIDeviceManager =
                created(|manager| (functions.create_device_manager)(&mut token, manager))?;
            manager.ResetDevice(&device, token)?;
            let all = (0..TEXTURES).map(|_| {
                let mut texture = None;
                device.CreateTexture2D(&like, None, Some(&mut texture))?;
                texture.ok_or_else(missing)
            });
            Ok(Textures {
                all: all.collect::<Result<_>>()?,
                context: context.ok_or_else(missing)?,
                _manager: manager,
                device,
                next: 0,
            })
        }
    }
}

/// Appends the picture in `sample` to `coded`. Returns whether it's a key frame.
fn read(sample: &IMFSample, coded: &mut Vec<u8>) -> Result<bool> {
    let (mut bytes, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: documented calls on valid objects. Between `Lock` and `Unlock` there are `size`
    // bytes at `bytes`, which are only read.
    unsafe {
        let key_frame = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        buffer.Lock(&mut bytes, None, Some(&mut size))?;
        if !bytes.is_null() {
            without_filling(std::slice::from_raw_parts(bytes, size as usize), coded);
        }
        buffer.Unlock()?;
        Ok(key_frame)
    }
}

/// The end of a transform, as Microsoft asks for whoever activated it.
fn shut_down(transform: &IMFTransform, activate: &IMFActivate) {
    // SAFETY: documented calls on valid objects, which aren't used after it.
    unsafe {
        let shut = transform.cast::<IMFShutdown>().and_then(|t| t.Shutdown());
        if shut.is_err() {
            let _ = activate.ShutdownObject();
        }
    }
}
