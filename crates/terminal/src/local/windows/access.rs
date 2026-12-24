//! Who may open the pipe, and whose it is.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    ACL, GetAce, GetTokenInformation, LABEL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSID, SYSTEM_MANDATORY_LABEL_ACE, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use windows_sys::core::PWSTR;

use super::{wide, worked};

/// How the number of an integrity level begins; the level itself comes after it.
const INTEGRITY: &str = "S-1-16-";
/// The level of a program that a person starts: `ME` in Windows' own words.
const MEDIUM: u32 = 0x2000;

/// Memory that Windows made for us.
struct Made(*mut c_void);

impl Drop for Made {
    fn drop(&mut self) {
        // SAFETY: made by a call that says to free it so, and freed once.
        unsafe { LocalFree(self.0) };
    }
}

/// What Windows is told about a pipe: who may open it.
pub struct Access(Made);

impl Access {
    pub fn only_this_user() -> io::Result<Access> {
        Access::said_in(&words(&this_user()?))
    }

    /// As `words` say it, in Windows' own language for that.
    fn said_in(words: &str) -> io::Result<Access> {
        let text = wide(words);
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the text ends in a zero, and the place for the answer lives longer than the
        // call.
        worked(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        })?;
        Ok(Access(Made(descriptor)))
    }

    /// For Windows to read, as long as this lives.
    pub fn descriptor(&self) -> *mut c_void {
        self.0.0
    }
}

/// In Windows' own words for it: `O:` who owns it, `D:P` who may open it, with nothing
/// inherited: the user, for everything (`FA`). `S:` a program below the usual integrity
/// (`ME`) may neither write (`NW`) nor read (`NR`).
fn words(user: &str) -> String {
    format!("O:{user}D:P(A;;FA;;;{user})S:(ML;;NWNR;;;ME)")
}

/// The user this process runs as, by their number (`S-1-5-21-…`).
fn this_user() -> io::Result<String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: this process has a handle on itself that needs no closing, and the place for
    // the answer lives longer than the call.
    worked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: just made, and nobody else's.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // A number takes at most 68 bytes. In eights, so that the answer lies as it has to.
    let mut answer = [0_u64; 32];
    let mut took = 0;
    // SAFETY: the buffer is as long as is said.
    worked(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            answer.as_mut_ptr().cast(),
            size_of_val(&answer) as u32,
            &mut took,
        )
    })?;
    // SAFETY: Windows wrote one there, whose number points into the same buffer.
    unsafe { number((*answer.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// A user's number as text.
///
/// # Safety
///
/// `user` points to one.
unsafe fn number(user: PSID) -> io::Result<String> {
    let mut text = std::ptr::null_mut();
    // SAFETY: the caller's word, and the place for the answer lives longer than the call.
    worked(unsafe { ConvertSidToStringSidW(user, &mut text) })?;
    // SAFETY: Windows made a text there that ends in a zero.
    Ok(unsafe { taken(text) })
}

/// A text that Windows made for us, which is freed.
///
/// # Safety
///
/// It ends in a zero, and nobody uses it after this.
unsafe fn taken(text: PWSTR) -> String {
    let made = Made(text.cast());
    let units = made.0.cast::<u16>();
    // SAFETY: the caller's word; it's freed only at the end of this.
    let units = unsafe {
        let len = (0..).take_while(|i| *units.add(*i) != 0).count();
        std::slice::from_raw_parts(units, len)
    };
    String::from_utf16_lossy(units)
}

/// What Windows says about a pipe or another open thing.
struct About {
    owner: PSID,
    label: *mut ACL,
    /// Both point into it. Held for that; only the tests read it.
    #[cfg_attr(not(test), expect(dead_code))]
    descriptor: Made,
}

impl About {
    fn of(thing: BorrowedHandle<'_>, what: OBJECT_SECURITY_INFORMATION) -> io::Result<About> {
        let mut owner: PSID = std::ptr::null_mut();
        let mut label = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the handle is open, and the places for the answers live longer than the
        // call; the others aren't asked for.
        let failed = unsafe {
            GetSecurityInfo(
                thing.as_raw_handle(),
                SE_KERNEL_OBJECT,
                what,
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut label,
                &mut descriptor,
            )
        };
        if failed != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(failed as i32));
        }
        Ok(About {
            owner,
            label,
            descriptor: Made(descriptor),
        })
    }
}

/// Whether this user owns `pipe`. Nobody but an administrator can make one that says so of
/// somebody else.
pub fn is_this_users(pipe: BorrowedHandle<'_>) -> io::Result<bool> {
    let about = About::of(pipe, OWNER_SECURITY_INFORMATION)?;
    if about.owner.is_null() {
        return Ok(false);
    }
    // SAFETY: it points into the descriptor, which `about` holds.
    Ok(unsafe { number(about.owner) }? == this_user()?)
}

/// Whether `pipe` has a label, as the app's always has, of at least the integrity that
/// programs usually have.
pub fn is_trusted(pipe: BorrowedHandle<'_>) -> io::Result<bool> {
    let about = About::of(pipe, LABEL_SECURITY_INFORMATION)?;
    // SAFETY: if there is a list, it is in the descriptor, which `about` holds.
    if about.label.is_null() || unsafe { (*about.label).AceCount } == 0 {
        return Ok(false);
    }
    let mut entry = std::ptr::null_mut();
    // SAFETY: the list has a first entry, and the place for the answer outlives the call.
    worked(unsafe { GetAce(about.label, 0, &mut entry) })?;
    let entry = entry.cast::<SYSTEM_MANDATORY_LABEL_ACE>();
    // SAFETY: only labels were asked for, so that is what the entry is.
    let level = unsafe { number((&raw mut (*entry).SidStart).cast()) }?;
    let level = level
        .strip_prefix(INTEGRITY)
        .and_then(|level| level.parse().ok());
    Ok(level.is_some_and(|level: u32| level >= MEDIUM))
}

#[cfg(test)]
pub mod tests {
    #![allow(clippy::unwrap_used)]
    use std::os::windows::io::AsHandle as _;

    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    use super::*;

    /// In Windows' own words, what is asked of a descriptor.
    fn said(descriptor: PSECURITY_DESCRIPTOR, what: u32) -> String {
        let mut text = std::ptr::null_mut();
        // SAFETY: Windows made the descriptor, and the place for the answer outlives the call.
        worked(unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                what,
                &mut text,
                std::ptr::null_mut(),
            )
        })
        .unwrap();
        // SAFETY: a text of Windows' that ends in a zero.
        unsafe { taken(text) }
    }

    /// The same of a pipe that was made.
    fn said_of(pipe: BorrowedHandle<'_>, what: u32) -> String {
        let about = About::of(pipe, what).unwrap();
        said(about.descriptor.0, what)
    }

    #[test]
    fn only_this_user_is_on_the_pipes_list() {
        let pipe = super::super::instance(&super::super::name::new(), 0).unwrap();
        let asked = Access::only_this_user().unwrap();
        for what in [
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            LABEL_SECURITY_INFORMATION,
        ] {
            let is = said_of(pipe.as_handle(), what);
            // Windows notes on the label's list that it could take over entries from a
            // folder (`AI`). None was: that one would say `ID` itself, and be one more.
            let entries = is.replacen("S:AI(", "S:(", 1);
            assert_eq!(entries, said(asked.descriptor(), what));
            assert_eq!(is.matches('(').count(), 1, "{is}");
        }
        assert!(is_this_users(pipe.as_handle()).unwrap());
        assert!(is_trusted(pipe.as_handle()).unwrap());
    }

    /// Ours, but for its label.
    pub fn labelled(name: &str, label: &str) -> OwnedHandle {
        let ours = words(&this_user().unwrap());
        let (rest, _) = ours.split_once("S:").unwrap();
        let access = Access::said_in(&format!("{rest}{label}")).unwrap();
        super::super::instance_for(name, 0, &access).unwrap()
    }

    #[test]
    fn a_pipe_with_a_low_label_or_none_isnt_trusted() {
        for label in ["S:(ML;;NW;;;LW)", ""] {
            let pipe = labelled(&super::super::name::new(), label);
            assert!(is_this_users(pipe.as_handle()).unwrap());
            assert!(!is_trusted(pipe.as_handle()).unwrap(), "{label:?}");
        }
    }

    #[test]
    fn what_belongs_to_the_system_is_told_apart() {
        let system = std::env::var_os("SystemRoot").unwrap();
        let file = std::path::Path::new(&system).join(r"System32\kernel32.dll");
        let file = std::fs::File::open(file).unwrap();
        assert!(!is_this_users(file.as_handle()).unwrap());
    }
}
