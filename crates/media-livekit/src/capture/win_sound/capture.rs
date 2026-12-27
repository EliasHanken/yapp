//! Capturing it: a WASAPI client for one program's sound, or for all but one's, read on a
//! thread of its own.
#![allow(unsafe_code)] // Win32 and COM; each block says why it is sound.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, E_POINTER, HANDLE, HWND};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    PROCESS_LOOPBACK_MODE, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVE_FORMAT_PCM, WAVEFORMATEX,
};
use windows::Win32::System::Com::BLOB;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetShellWindow, GetWindowThreadProcessId,
};
use windows::core::{Error, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement, w};
use yapp_client_core::call::{CaptureEnd, ShareTarget, SoundOf};

use super::builds::{may_have_it, why_not};
use super::programs::{Program, heard_apart, line_of};
use crate::capture::sound::{CHANNELS, ShareSound, SoundOut, SoundSource};
use crate::capture::win_com::Com;
use crate::capture::{Capture, CaptureError, StopOnDrop, win_build};
use crate::headless::SAMPLE_RATE;

/// How long Windows may take to start it.
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// How much Windows keeps for us, in its units of 100 ns: 200 ms, should we be late.
const BUFFER: i64 = 2_000_000;
/// The longest wait for sound before looking whether to stop.
const LOOK_EVERY_MS: u32 = 50;
/// Bytes of one moment: 16 bits for each side.
const MOMENT: usize = CHANNELS * size_of::<i16>();

/// What we came from, when we started.
static STARTED_BY: OnceLock<Vec<Program>> = OnceLock::new();

/// Looks at what started us while that's still there. Once, as the app starts.
pub(in crate::capture) fn remember_what_started_us() {
    STARTED_BY.get_or_init(|| line_of(std::process::id(), &running().unwrap_or_default()));
}

/// Whether this Windows may give the sound of what's shared.
pub(in crate::capture) fn supported() -> bool {
    may_have_it(win_build::number())
}

/// The sound that can go with `target`; `None` if it has none we may share: ours, that of a
/// program we came from, or that of one we can't tell.
pub(in crate::capture) fn sound_of(target: ShareTarget) -> Option<ShareSound> {
    let (of, whose) = match target {
        ShareTarget::Window(window) => {
            let (_, name) = heard_in(window)?;
            let name = Some(name).filter(|name| !name.is_empty());
            (SoundOf::App(name), Whose::Window(window))
        }
        ShareTarget::Screen(_) => (SoundOf::Computer, Whose::AllButOurs),
        ShareTarget::SystemPicker => return None,
    };
    Some(ShareSound {
        of,
        source: Arc::new(LoopbackSound(whose)),
    })
}

#[derive(Debug, Clone, Copy)]
enum Whose {
    /// The program whose window this is.
    Window(u64),
    AllButOurs,
}

impl Whose {
    /// What to ask Windows for: a program, and whether for its sound or for all but its.
    fn asked(self) -> std::result::Result<(u32, PROCESS_LOOPBACK_MODE), CaptureError> {
        Ok(match self {
            // Looked at anew: the window may be gone, and its number and its program's
            // another's by now.
            Whose::Window(window) => {
                let (program, _) = heard_in(window).ok_or(CaptureError::NotFound)?;
                (program, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
            }
            Whose::AllButOurs => (
                std::process::id(),
                PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            ),
        })
    }
}

struct LoopbackSound(Whose);

impl SoundSource for LoopbackSound {
    fn start(&self, out: SoundOut) -> std::result::Result<Capture, CaptureError> {
        let (program, mode) = self.0.asked()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stops = StopOnDrop(stop.clone());
        let (started, starting) = mpsc::channel();
        std::thread::Builder::new()
            .name("yapp-share-sound".into())
            .spawn(move || run(program, mode, &out, &started, &stop))
            .map_err(|e| CaptureError::Failed(format!("couldn't start capturing: {e}")))?;
        // Given up on, it stops as soon as it starts: `stops` goes.
        match starting.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(Capture::new(stops)),
            Ok(Err(e)) => {
                let why = why_not(win_build::number(), &e.to_string());
                Err(CaptureError::Failed(why))
            }
            Err(_) => Err(CaptureError::Failed("its sound didn't start".into())),
        }
    }
}

/// The program whose sound goes with `window`, and its name, if it can be shared.
fn heard_in(window: u64) -> Option<(u32, String)> {
    let program = program_of(HWND(window as usize as *mut _))?;
    remember_what_started_us();
    let at_start = STARTED_BY.get().map_or(&[][..], Vec::as_slice);
    let name = heard_apart(
        program,
        std::process::id(),
        shell(),
        at_start,
        &running().ok()?,
    )?;
    Some((program, name))
}

/// The program that draws `window`.
fn program_of(window: HWND) -> Option<u32> {
    // SAFETY: windows are asked about by number; one that is gone gives an error.
    let within = unsafe {
        FindWindowExW(
            Some(window),
            None,
            w!("Windows.UI.Core.CoreWindow"),
            PCWSTR::null(),
        )
    };
    // An app from the Store draws in a window of its own, inside one of Windows'.
    owner(within.unwrap_or(window))
}

/// The desktop's program, if it runs.
fn shell() -> Option<u32> {
    // SAFETY: a plain getter.
    owner(unsafe { GetShellWindow() })
}

fn owner(window: HWND) -> Option<u32> {
    let mut program = 0;
    // SAFETY: as in `program_of`, and somewhere to put the number.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut program)) };
    (thread != 0 && program != 0).then_some(program)
}

/// Every program that runs now.
fn running() -> Result<Vec<Program>> {
    // SAFETY: a list of our own, closed when `list` goes.
    let list = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }?);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut running = Vec::new();
    // SAFETY: a list that is open, and an entry that says its size.
    let mut next = unsafe { Process32FirstW(list.0, &mut entry) };
    while next.is_ok() {
        let end = entry.szExeFile.iter().position(|c| *c == 0);
        let file = &entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())];
        running.push(Program {
            id: entry.th32ProcessID,
            started_by: entry.th32ParentProcessID,
            file: String::from_utf16_lossy(file),
        });
        // SAFETY: as above.
        next = unsafe { Process32NextW(list.0, &mut entry) };
    }
    Ok(running)
}

/// The capturing thread: start, say on `started` how that went, then hand on what is played
/// until told to `stop`.
fn run(
    program: u32,
    mode: PROCESS_LOOPBACK_MODE,
    out: &SoundOut,
    started: &mpsc::Sender<Result<()>>,
    stop: &AtomicBool,
) {
    // Left last, once everything that came through it is let go of.
    let _com = Com::enter();
    let playing = match Playing::start(program, mode) {
        Ok(playing) => playing,
        Err(e) => {
            let _ = started.send(Err(e));
            return;
        }
    };
    let _ = started.send(Ok(()));
    while !stop.load(Ordering::SeqCst) {
        // SAFETY: an event that is open. A wait that ends without one is no matter.
        unsafe { WaitForSingleObject(playing.ready.0, LOOK_EVERY_MS) };
        if let Err(e) = playing.hand_on(out) {
            out.ended(CaptureEnd::Failed(e.to_string()));
            return;
        }
    }
}

/// A client that captures; stopped when dropped.
struct Playing {
    client: IAudioClient,
    sound: IAudioCaptureClient,
    /// Windows sets it when there is more.
    ready: Handle,
}

impl Playing {
    fn start(program: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<Self> {
        let client = activate(program, mode)?;
        let bytes = MOMENT as u32;
        // It has no form of its own to ask for: Windows makes it the one we want.
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * bytes,
            nBlockAlign: bytes as u16,
            wBitsPerSample: i16::BITS as u16,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // SAFETY: a client just made, in the order Microsoft documents; the format is valid
        // for the call, and the event stays open as long as the client.
        unsafe {
            let ready = Handle(CreateEventW(None, false, false, PCWSTR::null())?);
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            client.SetEventHandle(ready.0)?;
            let sound = client.GetService()?;
            client.Start()?;
            Ok(Playing {
                client,
                sound,
                ready,
            })
        }
    }

    /// Everything that waits goes to `out`.
    fn hand_on(&self, out: &SoundOut) -> Result<()> {
        // SAFETY: a client that captures. What `GetBuffer` gives is `moments` long in the
        // form asked for, and ours to read until `ReleaseBuffer`.
        unsafe {
            while self.sound.GetNextPacketSize()? > 0 {
                let (mut data, mut moments, mut flags) = (std::ptr::null_mut(), 0, 0);
                (self.sound).GetBuffer(&mut data, &mut moments, &mut flags, None, None)?;
                let bytes = moments as usize * MOMENT;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let samples = if silent || data.is_null() {
                    vec![0; bytes / size_of::<i16>()]
                } else {
                    let played = std::slice::from_raw_parts(data, bytes);
                    let samples = played.as_chunks().0.iter();
                    samples.map(|sample| i16::from_le_bytes(*sample)).collect()
                };
                self.sound.ReleaseBuffer(moments)?;
                out.sound(samples);
            }
        }
        Ok(())
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        // SAFETY: a client that was started.
        let _ = unsafe { self.client.Stop() };
    }
}

/// A client for the sound of `program` and all it started, or of all but those. Waits for
/// Windows as long as that takes: it may read what it was asked until it has answered.
fn activate(program: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<IAudioClient> {
    let mut asked = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: program,
                ProcessLoopbackMode: mode,
            },
        },
    };
    // Never dropped: that would have Windows free `asked`, which is ours.
    let wrapped = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of_val(&asked) as u32,
                        pBlobData: (&raw mut asked).cast(),
                    },
                },
            }),
        },
    });
    let (answer, answered) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Answered(answer).into();
    // SAFETY: the device's name is a constant, and everything pointed to lives until Windows
    // has answered; then the result is there to take.
    unsafe {
        let asking = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const *wrapped),
            &handler,
        )?;
        // No time limit: Windows may read `asked` until it answers, so leaving earlier would
        // free it too soon. Should it never answer, this thread waits on and captures
        // nothing; whoever asked has given up by then (`START_TIMEOUT`).
        answered.recv().map_err(|_| Error::from(E_POINTER))?;
        let (mut how, mut client) = (HRESULT(0), None::<IUnknown>);
        asking.GetActivateResult(&mut how, &mut client)?;
        how.ok()?;
        client.ok_or_else(|| Error::from(E_POINTER))?.cast()
    }
}

/// Says when Windows has answered. It does that on a thread of its own, which `implement`
/// allows for.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Answered(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Answered_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// A handle of ours, closed when dropped.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: ours, and open until now.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// None of these needs a sound card: GitHub's Windows has none.
#[cfg(test)]
mod tests {
    use std::time::Instant;

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
    };

    use super::*;

    #[test]
    fn a_whole_screens_sound_is_asked_for_without_ours() {
        let (program, mode) = Whose::AllButOurs.asked().unwrap();
        assert_eq!(program, std::process::id());
        assert_eq!(mode, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE);
        let screen = sound_of(ShareTarget::Screen(0)).unwrap();
        assert_eq!(screen.of, SoundOf::Computer);
    }

    #[test]
    fn a_window_of_ours_has_no_sound_to_share_nor_has_one_that_is_gone() {
        // SAFETY: a plain window of a class Windows has, not shown, and closed below on
        // this thread.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("YAPP's test of a share's sound"),
                WS_POPUP,
                0,
                0,
                64,
                64,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let ours = window.0 as usize as u64;
        assert_eq!(program_of(window), Some(std::process::id()));
        assert!(sound_of(ShareTarget::Window(ours)).is_none());
        assert!(Whose::Window(ours).asked().is_err(), "nor asked for later");
        // SAFETY: the window made above.
        unsafe { DestroyWindow(window) }.unwrap();
        assert!(sound_of(ShareTarget::Window(ours)).is_none());
    }

    #[test]
    fn what_started_us_is_known_and_has_no_sound_to_share() {
        let running = running().unwrap();
        let line = line_of(std::process::id(), &running);
        assert_eq!(line[0].id, std::process::id());
        let parent = line.get(1).expect("cargo, which waits for us");
        let us = std::process::id();
        assert_eq!(heard_apart(parent.id, us, None, &[], &running), None);
    }

    /// With a sound card it captures, and without one Windows may say no. Either way it
    /// answers, and one that was let go of ends by itself without a word.
    #[tokio::test(flavor = "multi_thread")]
    async fn starting_it_is_answered_and_letting_go_ends_it() {
        let (ended, said) = mpsc::channel();
        let (out, _source, feeding) = SoundOut::new(move |why| {
            let _ = ended.send(why);
        });
        let sound = LoopbackSound(Whose::AllButOurs);
        let from = Instant::now();
        let started = tokio::task::spawn_blocking(move || sound.start(out));
        match started.await.unwrap() {
            Ok(capture) => {
                println!("it captures here");
                std::thread::sleep(Duration::from_millis(300));
                drop(capture);
                // The thread's own way to say anything goes with it.
                feeding.abort();
                let after = said.recv_timeout(Duration::from_secs(5));
                assert_eq!(after, Err(mpsc::RecvTimeoutError::Disconnected));
            }
            Err(CaptureError::Failed(why)) => {
                println!("not here: {why}");
                assert!(why.contains("Windows") || why.contains("start"), "{why}");
            }
            Err(other) => panic!("{other:?}"),
        }
        assert!(from.elapsed() < START_TIMEOUT * 3);
    }
}
