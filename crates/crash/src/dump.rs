//! Reading a minidump at the next launch (beta slice 8): only what a report may hold.
//! The exception's name, and the crashing thread's frames as `module+0xoffset`, walked
//! by frame pointers. Nothing from the dump's memory is copied out: stack words are
//! read only as addresses and then named by the module they fall in. The dump itself
//! is deleted by the caller and never sent.
//!
//! Every read is bounds-checked: a truncated or hostile file gives `None`, never a
//! panic. Layouts are the minidump format's (Microsoft's, as Breakpad and
//! `minidump-writer` write it).

use yapp_protocol::crash::CrashKind;

use crate::report::Crash;

/// Most frames a native report keeps.
const MAX_FRAMES: usize = 48;

const SIGNATURE: u32 = 0x504d_444d; // "MDMP"
const THREAD_LIST: u32 = 3;
const MODULE_LIST: u32 = 4;
const EXCEPTION: u32 = 6;
const SYSTEM_INFO: u32 = 7;

const ARCH_AMD64: u16 = 9;
const ARCH_ARM64: u16 = 12;
const ARCH_ARM64_BREAKPAD: u16 = 0x8003;

const PLATFORM_WINDOWS: u32 = 2;
const PLATFORM_MACOS: u32 = 0x8101;

/// The crash a dump describes, as a report would say it, or `None` if it can't be read.
pub fn summarize(dump: &[u8]) -> Option<Crash> {
    let md = Minidump::parse(dump)?;
    let (arch, platform) = md.system_info()?;
    let exception = md.stream(EXCEPTION)?;
    let thread_id = md.u32(exception)?;
    let code = md.u32(exception + 8)?;
    let flags = md.u32(exception + 12)?;
    let info2 = md.u64(exception + 40 + 2 * 8)?;
    let context = md.location(exception + 160)?;
    let regs = Registers::read(&md, context, arch)?;
    let modules = md.modules();
    let stack = md.stack_of(thread_id);
    let frames = walk(&md, &regs, stack, &modules)
        .into_iter()
        .map(|address| name_of(address, &modules))
        .collect();
    Some(Crash {
        kind: CrashKind::Native,
        summary: exception_name(platform, code, flags, info2),
        location: None,
        thread: None,
        frames,
    })
}

/// What a dump that couldn't be read is reported as: that a crash happened, nothing
/// more.
pub fn unreadable() -> Crash {
    Crash {
        kind: CrashKind::Native,
        summary: "a native crash whose dump couldn't be read".into(),
        location: None,
        thread: None,
        frames: Vec::new(),
    }
}

struct Minidump<'a> {
    bytes: &'a [u8],
    /// `(stream type, offset, size)` per directory entry.
    streams: Vec<(u32, usize, usize)>,
}

/// A loaded module: where it is, and its file name only (never its folder).
struct Module {
    base: u64,
    size: u64,
    name: String,
}

/// A thread's stack as the dump holds it: its address and where its bytes are.
#[derive(Clone, Copy)]
struct Stack {
    start: u64,
    offset: usize,
    len: usize,
}

impl<'a> Minidump<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Minidump<'a>> {
        let mut md = Minidump {
            bytes,
            streams: Vec::new(),
        };
        if md.u32(0)? != SIGNATURE {
            return None;
        }
        let count = md.u32(8)? as usize;
        let directory = md.u32(12)? as usize;
        for i in 0..count.min(256) {
            let at = directory.checked_add(i.checked_mul(12)?)?;
            let kind = md.u32(at)?;
            let (size, offset) = (md.u32(at + 4)? as usize, md.u32(at + 8)? as usize);
            md.streams.push((kind, offset, size));
        }
        Some(md)
    }

    fn slice(&self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.bytes.get(at..at.checked_add(len)?)
    }

    fn u16(&self, at: usize) -> Option<u16> {
        Some(u16::from_le_bytes(self.slice(at, 2)?.try_into().ok()?))
    }

    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.slice(at, 4)?.try_into().ok()?))
    }

    fn u64(&self, at: usize) -> Option<u64> {
        Some(u64::from_le_bytes(self.slice(at, 8)?.try_into().ok()?))
    }

    /// A location descriptor at `at`: `(size, offset)`, as the offset of its data.
    fn location(&self, at: usize) -> Option<(usize, usize)> {
        Some((self.u32(at)? as usize, self.u32(at + 4)? as usize))
    }

    /// Where the first stream of `kind` starts.
    fn stream(&self, kind: u32) -> Option<usize> {
        self.streams
            .iter()
            .find(|(k, _, _)| *k == kind)
            .map(|(_, offset, _)| *offset)
    }

    fn system_info(&self) -> Option<(u16, u32)> {
        let at = self.stream(SYSTEM_INFO)?;
        Some((self.u16(at)?, self.u32(at + 20)?))
    }

    fn modules(&self) -> Vec<Module> {
        let Some(at) = self.stream(MODULE_LIST) else {
            return Vec::new();
        };
        let count = self.u32(at).unwrap_or(0) as usize;
        (0..count.min(4096))
            .filter_map(|i| {
                let entry = at + 4 + i * 108;
                let base = self.u64(entry)?;
                let size = u64::from(self.u32(entry + 8)?);
                let name = self.string(self.u32(entry + 20)? as usize)?;
                Some(Module {
                    base,
                    size,
                    name: file_name(&name).to_owned(),
                })
            })
            .collect()
    }

    /// A `MINIDUMP_STRING`: a byte length, then UTF-16.
    fn string(&self, at: usize) -> Option<String> {
        let len = (self.u32(at)? as usize).min(4096);
        let units: Vec<u16> = self
            .slice(at + 4, len)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    fn stack_of(&self, thread_id: u32) -> Option<Stack> {
        let at = self.stream(THREAD_LIST)?;
        let count = self.u32(at)? as usize;
        (0..count.min(4096)).find_map(|i| {
            let entry = at + 4 + i * 48;
            (self.u32(entry)? == thread_id).then_some(())?;
            Some(Stack {
                start: self.u64(entry + 24)?,
                len: self.u32(entry + 32)? as usize,
                offset: self.u32(entry + 36)? as usize,
            })
        })
    }

    /// The word at `address` in `stack`, if the dump holds it.
    fn stack_word(&self, stack: Stack, address: u64) -> Option<u64> {
        let from = usize::try_from(address.checked_sub(stack.start)?).ok()?;
        if from.checked_add(8)? > stack.len {
            return None;
        }
        self.u64(stack.offset.checked_add(from)?)
    }
}

/// The registers a frame-pointer walk needs.
struct Registers {
    pc: u64,
    sp: u64,
    fp: u64,
    /// arm64's link register: the caller of a function that hasn't set up its frame.
    lr: Option<u64>,
}

impl Registers {
    fn read(md: &Minidump<'_>, (size, at): (usize, usize), arch: u16) -> Option<Registers> {
        let reg = |offset: usize| (offset + 8 <= size).then(|| md.u64(at + offset)).flatten();
        match arch {
            ARCH_AMD64 => Some(Registers {
                pc: reg(248)?,
                sp: reg(152)?,
                fp: reg(160)?,
                lr: None,
            }),
            // Both arm64 layouts keep x29 (fp), x30 (lr), sp and pc at these offsets.
            ARCH_ARM64 | ARCH_ARM64_BREAKPAD => Some(Registers {
                pc: reg(264)?,
                sp: reg(256)?,
                fp: reg(240)?,
                lr: reg(248),
            }),
            _ => None,
        }
    }
}

/// The crashing thread's return addresses, innermost first: its pc, then (on arm64)
/// its link register, then each saved return address up the frame-pointer chain. A
/// walk stops at an address in no module, or a frame pointer that leaves the stack or
/// doesn't move up it.
fn walk(md: &Minidump<'_>, regs: &Registers, stack: Option<Stack>, modules: &[Module]) -> Vec<u64> {
    let known = |address: u64| modules.iter().any(|m| m.contains(address));
    let mut frames = vec![regs.pc];
    if let Some(lr) = regs.lr.map(strip_pointer_auth).filter(|a| known(*a)) {
        frames.push(lr);
    }
    let Some(stack) = stack else {
        return frames;
    };
    let mut fp = regs.fp;
    let mut below = regs.sp;
    while frames.len() < MAX_FRAMES && fp >= below {
        let (Some(next), Some(ret)) = (
            md.stack_word(stack, fp),
            fp.checked_add(8).and_then(|a| md.stack_word(stack, a)),
        ) else {
            break;
        };
        let ret = strip_pointer_auth(ret);
        if !known(ret) {
            break;
        }
        if frames.last() != Some(&ret) {
            frames.push(ret);
        }
        below = fp.saturating_add(16);
        fp = next;
    }
    frames.truncate(MAX_FRAMES);
    frames
}

/// arm64e signs return addresses in their top bits; user addresses fit in 47 bits.
fn strip_pointer_auth(address: u64) -> u64 {
    address & 0x0000_7fff_ffff_ffff
}

impl Module {
    fn contains(&self, address: u64) -> bool {
        address >= self.base && address - self.base < self.size
    }
}

/// `module+0x1a2b`, or `?` for an address in no module (never the address itself).
fn name_of(address: u64, modules: &[Module]) -> String {
    match modules.iter().find(|m| m.contains(address)) {
        Some(m) => format!("{}+{:#x}", m.name, address - m.base),
        None => "?".into(),
    }
}

/// The last part of a path, `/` or `\` separated.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The exception as its platform names it.
fn exception_name(platform: u32, code: u32, flags: u32, info2: u64) -> String {
    match platform {
        PLATFORM_MACOS => mac_exception(code, flags, info2),
        PLATFORM_WINDOWS => windows_exception(code),
        _ => format!("exception {code:#x}"),
    }
}

fn mac_exception(kind: u32, code: u32, subcode: u64) -> String {
    let name = match kind {
        1 => "EXC_BAD_ACCESS",
        2 => "EXC_BAD_INSTRUCTION",
        3 => "EXC_ARITHMETIC",
        4 => "EXC_EMULATION",
        5 => "EXC_SOFTWARE",
        6 => "EXC_BREAKPOINT",
        10 => "EXC_CRASH",
        11 => "EXC_RESOURCE",
        12 => "EXC_GUARD",
        _ => return format!("Mach exception {kind}"),
    };
    let detail = match (kind, code) {
        (1, 1) => Some("KERN_INVALID_ADDRESS".to_owned()),
        (1, 2) => Some("KERN_PROTECTION_FAILURE".to_owned()),
        // EXC_SOFT_SIGNAL: the signal is the subcode.
        (5, 0x10003) => Some(signal_name(subcode)),
        _ => None,
    };
    match detail {
        Some(detail) => format!("{name} ({detail})"),
        None => name.to_owned(),
    }
}

fn signal_name(signal: u64) -> String {
    match signal {
        4 => "SIGILL".into(),
        5 => "SIGTRAP".into(),
        6 => "SIGABRT".into(),
        8 => "SIGFPE".into(),
        10 => "SIGBUS".into(),
        11 => "SIGSEGV".into(),
        n => format!("signal {n}"),
    }
}

fn windows_exception(code: u32) -> String {
    match code {
        0xC000_0005 => "EXCEPTION_ACCESS_VIOLATION".into(),
        0xC000_001D => "EXCEPTION_ILLEGAL_INSTRUCTION".into(),
        0xC000_0094 => "EXCEPTION_INT_DIVIDE_BY_ZERO".into(),
        0xC000_00FD => "EXCEPTION_STACK_OVERFLOW".into(),
        0xC000_0374 => "STATUS_HEAP_CORRUPTION".into(),
        0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN".into(),
        0x8000_0003 => "EXCEPTION_BREAKPOINT".into(),
        n => format!("exception {n:#010x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal arm64 macOS minidump: one module, one thread whose stack holds a frame
    /// chain, a marker string, and an exception in that thread.
    fn synthetic(marker: &[u8]) -> Vec<u8> {
        const BASE: u64 = 0x1_0000_0000;
        const STACK: u64 = 0x7000_0000;
        let mut out = vec![0u8; 32];
        let put32 = |out: &mut Vec<u8>, at: usize, v: u32| {
            out[at..at + 4].copy_from_slice(&v.to_le_bytes());
        };
        let put64 = |out: &mut Vec<u8>, at: usize, v: u64| {
            out[at..at + 8].copy_from_slice(&v.to_le_bytes());
        };
        // Module name, as UTF-16 with a folder that must not show.
        let name_at = out.len();
        let name: Vec<u16> = "/Users/someone/Apps/YAPP.app/Contents/MacOS/YAPP"
            .encode_utf16()
            .collect();
        out.extend_from_slice(&((name.len() * 2) as u32).to_le_bytes());
        for unit in &name {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        // Stack: frame at +0x40 -> frame at +0x80 -> 0 (end); marker at +0x100.
        let stack_at = out.len();
        out.resize(stack_at + 0x200, 0);
        put64(&mut out, stack_at + 0x40, STACK + 0x80);
        put64(&mut out, stack_at + 0x48, BASE + 0x2000);
        put64(&mut out, stack_at + 0x80, 0);
        put64(&mut out, stack_at + 0x88, BASE + 0x3000);
        out[stack_at + 0x100..stack_at + 0x100 + marker.len()].copy_from_slice(marker);
        // Context (CONTEXT_ARM64_OLD prefix).
        let context_at = out.len();
        out.resize(context_at + 272, 0);
        put64(&mut out, context_at + 240, STACK + 0x40); // fp
        put64(&mut out, context_at + 248, BASE + 0x1000); // lr
        put64(&mut out, context_at + 256, STACK + 0x10); // sp
        put64(&mut out, context_at + 264, BASE + 0x0abc); // pc
        // Streams.
        let system_at = out.len();
        out.resize(system_at + 56, 0);
        out[system_at..system_at + 2].copy_from_slice(&ARCH_ARM64_BREAKPAD.to_le_bytes());
        put32(&mut out, system_at + 20, PLATFORM_MACOS);
        let modules_at = out.len();
        out.resize(modules_at + 4 + 108, 0);
        put32(&mut out, modules_at, 1);
        put64(&mut out, modules_at + 4, BASE);
        put32(&mut out, modules_at + 4 + 8, 0x10_0000);
        put32(&mut out, modules_at + 4 + 20, name_at as u32);
        let threads_at = out.len();
        out.resize(threads_at + 4 + 48, 0);
        put32(&mut out, threads_at, 1);
        put32(&mut out, threads_at + 4, 77);
        put64(&mut out, threads_at + 4 + 24, STACK);
        put32(&mut out, threads_at + 4 + 32, 0x200);
        put32(&mut out, threads_at + 4 + 36, stack_at as u32);
        let exception_at = out.len();
        out.resize(exception_at + 168, 0);
        put32(&mut out, exception_at, 77);
        put32(&mut out, exception_at + 8, 1); // EXC_BAD_ACCESS
        put32(&mut out, exception_at + 12, 1); // KERN_INVALID_ADDRESS
        put32(&mut out, exception_at + 160, 272);
        put32(&mut out, exception_at + 164, context_at as u32);
        let directory_at = out.len();
        for (kind, at, size) in [
            (SYSTEM_INFO, system_at, 56),
            (MODULE_LIST, modules_at, 112),
            (THREAD_LIST, threads_at, 52),
            (EXCEPTION, exception_at, 168),
        ] {
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&(size as u32).to_le_bytes());
            out.extend_from_slice(&(at as u32).to_le_bytes());
        }
        put32(&mut out, 0, SIGNATURE);
        put32(&mut out, 8, 4);
        put32(&mut out, 12, directory_at as u32);
        out
    }

    #[test]
    fn a_dump_reads_as_its_exception_and_module_offsets() {
        let crash = summarize(&synthetic(b"my secret message")).expect("readable");
        assert_eq!(crash.kind, CrashKind::Native);
        assert_eq!(crash.summary, "EXC_BAD_ACCESS (KERN_INVALID_ADDRESS)");
        assert_eq!(
            crash.frames,
            ["YAPP+0xabc", "YAPP+0x1000", "YAPP+0x2000", "YAPP+0x3000"]
        );
        let text = format!("{crash:?}");
        assert!(
            !text.contains("secret") && !text.contains("someone"),
            "{text}"
        );
    }

    #[test]
    fn a_truncated_or_foreign_file_is_unreadable() {
        let dump = synthetic(b"x");
        for len in [0, 4, 31, dump.len() / 2, dump.len() - 1] {
            // Never a panic; at worst nothing.
            let _ = summarize(&dump[..len]);
        }
        assert!(summarize(b"not a minidump at all").is_none());
        let mut wrong = dump.clone();
        wrong[0] = b'X';
        assert!(summarize(&wrong).is_none());
    }

    #[test]
    fn exceptions_read_by_platform() {
        assert_eq!(
            exception_name(PLATFORM_MACOS, 5, 0x10003, 6),
            "EXC_SOFTWARE (SIGABRT)"
        );
        assert_eq!(
            exception_name(PLATFORM_WINDOWS, 0xC000_0005, 0, 0),
            "EXCEPTION_ACCESS_VIOLATION"
        );
        assert_eq!(exception_name(0x8201, 11, 0, 0), "exception 0xb");
    }
}
