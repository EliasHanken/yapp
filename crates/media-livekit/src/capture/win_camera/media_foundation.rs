//! Media Foundation, looked up when a camera is first asked for, or a video
//! (`crate::videos`).
//!
//! Windows N and KN editions come without it, until the person installs the Media
//! Feature Pack. Calling its functions the usual way would make the app import its DLLs,
//! and then it wouldn't start there at all. So they're found by name at run time, and
//! without them only the camera is missing.
#![allow(unsafe_code)] // Win32 and COM; each block says why it is sound.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::sync::OnceLock;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaSource, IMFMediaType, IMFSourceReader,
    MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_VERSION, MFSTARTUP_LITE,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Error, GUID, HRESULT, Interface, PCSTR, PCWSTR, PWSTR, Result, s, w};

use crate::capture::CaptureError;

/// Said where Media Foundation isn't installed.
const MISSING: &str = "this edition of Windows comes without camera support: install the \
                       Media Feature Pack in Settings › Optional features";

/// The functions used, with the signatures Microsoft documents. Interfaces go in and
/// out as raw pointers; those coming out carry a reference for us.
struct Functions {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    create_attributes: unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT,
    create_media_type: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    enum_device_sources:
        unsafe extern "system" fn(*mut c_void, *mut *mut *mut c_void, *mut u32) -> HRESULT,
    create_reader: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

impl Functions {
    /// The functions, looked up once; `None` where Windows doesn't have them.
    fn get() -> Option<&'static Functions> {
        static FOUND: OnceLock<Option<Functions>> = OnceLock::new();
        FOUND
            .get_or_init(|| {
                Functions::look_up()
                    .inspect_err(|e| tracing::info!(error = %e, "no Media Foundation"))
                    .ok()
            })
            .as_ref()
    }

    fn look_up() -> Result<Functions> {
        let platform = library(w!("mfplat.dll"))?;
        let devices = library(w!("mf.dll"))?;
        let reader = library(w!("mfreadwrite.dll"))?;
        // SAFETY: each field has the signature Microsoft documents for that name.
        unsafe {
            Ok(Functions {
                startup: function(platform, s!("MFStartup"))?,
                shutdown: function(platform, s!("MFShutdown"))?,
                create_attributes: function(platform, s!("MFCreateAttributes"))?,
                create_media_type: function(platform, s!("MFCreateMediaType"))?,
                enum_device_sources: function(devices, s!("MFEnumDeviceSources"))?,
                create_reader: function(reader, s!("MFCreateSourceReaderFromMediaSource"))?,
            })
        }
    }
}

/// Load one of Windows' own DLLs, for good: never unloaded, so its functions stay.
pub(crate) fn library(name: PCWSTR) -> Result<HMODULE> {
    // SAFETY: a constant, null-terminated name, looked for in the system folder only.
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
}

/// The function `name` of a `library`, as an `F`.
///
/// # Safety
/// `F` is a function pointer with the signature that function has.
pub(crate) unsafe fn function<F: Copy>(library: HMODULE, name: PCSTR) -> Result<F> {
    type Found = unsafe extern "system" fn() -> isize;
    const { assert!(size_of::<F>() == size_of::<Found>()) };
    // SAFETY: a library that is loaded, and a constant, null-terminated name.
    let found: Found = unsafe { GetProcAddress(library, name) }.ok_or_else(Error::from_thread)?;
    // SAFETY: from one function pointer to another of the same size, which has the
    // function's own signature, per the caller.
    Ok(unsafe { std::mem::transmute_copy::<Found, F>(&found) })
}

/// Media Foundation, started on this thread until dropped.
pub(crate) struct MediaFoundation {
    functions: &'static Functions,
    /// Let go of after Media Foundation (`Drop` runs before the fields go).
    _com: Com,
}

impl MediaFoundation {
    pub(crate) fn start() -> std::result::Result<Self, CaptureError> {
        let functions = Functions::get().ok_or_else(|| CaptureError::Failed(MISSING.into()))?;
        let com = Com::enter();
        // SAFETY: the documented call; matched by `MFShutdown` on drop.
        unsafe { (functions.startup)(MF_VERSION, MFSTARTUP_LITE) }
            .ok()
            .map_err(|e| {
                CaptureError::Failed(format!("Windows' camera support didn't start: {e}"))
            })?;
        Ok(MediaFoundation {
            functions,
            _com: com,
        })
    }

    /// The cameras there are now. Opens none.
    pub(super) fn cameras(&self) -> Result<Vec<Device>> {
        let mut found: *mut *mut c_void = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: the attributes are valid for the call; on success `found` is an array
        // of `count` activation objects, each with a reference for us, which we free.
        unsafe {
            let wanted = self.attributes()?;
            wanted.SetGUID(
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
            )?;
            (self.functions.enum_device_sources)(wanted.as_raw(), &mut found, &mut count).ok()?;
            if found.is_null() {
                return Ok(Vec::new());
            }
            let devices = std::slice::from_raw_parts(found, count as usize)
                .iter()
                .filter(|device| !device.is_null())
                .map(|device| Device(IMFActivate::from_raw(*device)))
                .collect();
            CoTaskMemFree(Some(found.cast_const().cast()));
            Ok(devices)
        }
    }

    /// A reader for the pictures of `source`, which shuts `source` down when released.
    pub(super) fn reader(&self, source: &IMFMediaSource) -> Result<IMFSourceReader> {
        created(|reader| {
            // SAFETY: a valid source, no attributes, and somewhere to put the reader.
            unsafe { (self.functions.create_reader)(source.as_raw(), std::ptr::null_mut(), reader) }
        })
    }

    pub(crate) fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: somewhere to put the media type.
        created(|media_type| unsafe { (self.functions.create_media_type)(media_type) })
    }

    pub(crate) fn attributes(&self) -> Result<IMFAttributes> {
        // SAFETY: somewhere to put the attributes; room for one to begin with.
        created(|attributes| unsafe { (self.functions.create_attributes)(attributes, 1) })
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: matches the `MFStartup` in `start`.
        let _ = unsafe { (self.functions.shutdown)() };
    }
}

/// The interface a function puts where it is told to.
pub(crate) fn created<T: Interface>(create: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut out = std::ptr::null_mut();
    create(&mut out).ok()?;
    if out.is_null() {
        return Err(Error::empty());
    }
    // SAFETY: on success Windows put a `T` there, with a reference for us; every caller
    // names the interface its function documents.
    Ok(unsafe { T::from_raw(out) })
}

/// COM on this thread until dropped.
struct Com {
    entered: bool,
    /// COM is left on the thread that entered it.
    _this_thread: PhantomData<*const ()>,
}

impl Com {
    fn enter() -> Com {
        // SAFETY: the documented call; matched by `CoUninitialize` where it succeeded.
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com {
            // It fails where something else on this thread chose the other threading
            // model: COM is there then, and Media Foundation works under either.
            entered: entered.is_ok(),
            _this_thread: PhantomData,
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.entered {
            // SAFETY: matches the `CoInitializeEx` that succeeded, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// A camera Windows lists, not opened.
pub(super) struct Device(IMFActivate);

impl Device {
    /// The system's own id for it (its symbolic link), the same between runs while it
    /// stays in the same socket.
    pub(super) fn id(&self) -> Option<String> {
        self.string(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)
    }

    pub(super) fn name(&self) -> Option<String> {
        self.string(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
    }

    /// Open it. Refused with `E_ACCESSDENIED` where Windows' privacy settings keep the
    /// camera from desktop apps.
    pub(super) fn open(&self) -> Result<IMFMediaSource> {
        // SAFETY: a valid activation object; a video capture device's makes a source.
        unsafe { self.0.ActivateObject() }
    }

    fn string(&self, key: &GUID) -> Option<String> {
        let (mut text, mut length) = (PWSTR::null(), 0);
        // SAFETY: on success `text` is a null-terminated string that is ours to free.
        unsafe {
            self.0
                .GetAllocatedString(key, &mut text, &mut length)
                .ok()?;
            if text.is_null() {
                return None;
            }
            let read = String::from_utf16_lossy(text.as_wide());
            CoTaskMemFree(Some(text.as_ptr().cast_const().cast()));
            Some(read)
        }
    }
}
