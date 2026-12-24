//! The person's shell, in a console of its own that this program holds the other end of
//! (ConPTY). It speaks escape codes in UTF-8 on both sides.

use std::io::{self, PipeReader, PipeWriter, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, OwnedHandle};

use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR,
    ResizePseudoConsole,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
};

use super::command::Program;
use super::{owned, worked};
use crate::grid::Size;
use crate::shell::LocalKeys;

/// Types into the shell.
pub struct Input(PipeWriter);

impl Input {
    /// Passes keys on, waiting while the console doesn't read.
    pub fn type_in(&mut self, keys: LocalKeys<'_>) -> io::Result<()> {
        self.0.write_all(keys.0)
    }
}

/// The running shell.
pub struct Shell {
    pub console: Console,
    process: OwnedHandle,
}

impl Shell {
    /// Starts the first of `programs` that will, with the environment and the folder that
    /// this program has. Also returns what types into it, and what it prints.
    pub fn start(programs: &[Program], size: Size) -> io::Result<(Shell, Input, PipeReader)> {
        let (typed, input) = io::pipe()?;
        let (output, printed) = io::pipe()?;
        let console = Console::open(size, &typed, &printed)?;
        let mut failed = io::ErrorKind::NotFound.into();
        for program in programs {
            match console.run(program) {
                Ok(process) => return Ok((Shell { console, process }, Input(input), output)),
                Err(e) => failed = e,
            }
        }
        Err(failed)
    }

    /// Its process, to wait for.
    pub fn process(&self) -> io::Result<OwnedHandle> {
        self.process.try_clone()
    }

    /// The code to leave with, once the shell has ended.
    pub fn code(&self) -> u8 {
        let mut code = 1;
        // SAFETY: the process is open, and the place for the answer outlives the call.
        let _ = worked(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) });
        // Windows has more of them than fit, for a program that crashed.
        u8::try_from(code).unwrap_or(1)
    }
}

/// The console the shell runs in. If it isn't closed it ends with this program, by whatever
/// cause, and the shell then hears that its window is gone, as when a window is closed.
pub struct Console(HPCON);

impl Console {
    fn open(size: Size, typed: &PipeReader, printed: &PipeWriter) -> io::Result<Console> {
        let mut console = 0;
        // SAFETY: both pipes are open; the console takes copies of them. The place for the
        // answer outlives the call.
        let result = unsafe {
            CreatePseudoConsole(
                coord(size),
                typed.as_raw_handle(),
                printed.as_raw_handle(),
                // What the window shows already stays, and the shell begins below it.
                PSEUDOCONSOLE_INHERIT_CURSOR,
                &mut console,
            )
        };
        succeeded(result)?;
        Ok(Console(console))
    }

    pub fn resize(&self, size: Size) {
        // SAFETY: the console is open. Fails only when it's gone, which shows elsewhere.
        unsafe { ResizePseudoConsole(self.0, coord(size)) };
    }

    /// Ends everything that still runs in it. Waits until what it printed was read.
    pub fn close(self) {
        // SAFETY: it's open, and nobody can use it after this.
        unsafe { ClosePseudoConsole(self.0) };
    }

    fn run(&self, program: &Program) -> io::Result<OwnedHandle> {
        let path: Vec<u16> = program.path.as_os_str().encode_wide().chain([0]).collect();
        let mut line = program.line();
        let attributes = Attributes::of(self)?;
        let mut start = STARTUPINFOEXW::default();
        start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // None given, or it would get this program's own instead of its console's.
        start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        start.lpAttributeList = attributes.list();
        let mut made = PROCESS_INFORMATION::default();
        // SAFETY: path and line end in a zero, the line may be written to, the start
        // information says how long it is, and all of it outlives the call.
        worked(unsafe {
            CreateProcessW(
                path.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                // Inherits nothing: with an end of the pipes it could read what is typed.
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                std::ptr::null(),
                &raw const start.StartupInfo,
                &mut made,
            )
        })?;
        // SAFETY: both were just made for us. The thread's isn't needed.
        let (process, _thread) = unsafe { (owned(made.hProcess), owned(made.hThread)) };
        process
    }
}

/// Tells a new process which console is its own.
struct Attributes(Vec<usize>);

impl Attributes {
    fn of(console: &Console) -> io::Result<Attributes> {
        let mut bytes = 0;
        // SAFETY: without a list it only says how long one is.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut bytes) };
        let mut room = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: there is as much room as was asked for, and it's aligned for pointers.
        worked(unsafe {
            InitializeProcThreadAttributeList(room.as_mut_ptr().cast(), 1, 0, &mut bytes)
        })?;
        let attributes = Attributes(room);
        // SAFETY: the list is ready and has room for one. For this one the value is the
        // console itself, not a place that holds it.
        worked(unsafe {
            UpdateProcThreadAttribute(
                attributes.list(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console.0 as *const _,
                size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        })?;
        Ok(attributes)
    }

    fn list(&self) -> *mut std::ffi::c_void {
        self.0.as_ptr().cast_mut().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: it was made ready in `of`, and is used no more.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

fn coord(size: Size) -> COORD {
    let within = |n: u16| i16::try_from(n).unwrap_or(i16::MAX);
    COORD {
        X: within(size.cols),
        Y: within(size.rows),
    }
}

/// The other way in which Windows says that something failed.
fn succeeded(result: i32) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}
