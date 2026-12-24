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
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use windows_sys::core::PWSTR;

use super::{wide, worked};

/// Memory that Windows made for us.
struct Made(*mut c_void);

impl Drop for Made {
    fn drop(&mut self) {
        // SAFETY: made by a call that says to free it so, and freed once.
        unsafe { LocalFree(self.0) };
    }
}

/// What Windows is told about a pipe that only this user may open.
pub struct OnlyThisUser(Made);

impl OnlyThisUser {
    pub fn new() -> io::Result<OnlyThisUser> {
        let text = wide(&words(&this_user()?));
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
        Ok(OnlyThisUser(Made(descriptor)))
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

/// Whether this user owns `pipe`. Nobody but an administrator can make one that says so of
/// somebody else.
pub fn is_this_users(pipe: BorrowedHandle<'_>) -> io::Result<bool> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the pipe is open, and the places for the answers live longer than the call; the
    // others aren't asked for.
    let failed = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if failed != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(failed as i32));
    }
    let _descriptor = Made(descriptor);
    if owner.is_null() {
        return Ok(false);
    }
    // SAFETY: it points into the descriptor, which is freed after this.
    Ok(unsafe { number(owner) }? == this_user()?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::os::windows::io::AsHandle as _;

    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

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
        let mut descriptor = std::ptr::null_mut();
        let mut none = [std::ptr::null_mut(); 2];
        let [owner, group] = &mut none;
        // SAFETY: as in `is_this_users`.
        let failed = unsafe {
            GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                what,
                owner,
                group,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(failed, ERROR_SUCCESS);
        let made = Made(descriptor);
        said(made.0, what)
    }

    #[test]
    fn only_this_user_is_on_the_pipes_list() {
        let pipe = super::super::instance(&super::super::name::new(), 0).unwrap();
        let asked = OnlyThisUser::new().unwrap();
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
    }

    #[test]
    fn what_belongs_to_the_system_is_told_apart() {
        let system = std::env::var_os("SystemRoot").unwrap();
        let file = std::path::Path::new(&system).join(r"System32\kernel32.dll");
        let file = std::fs::File::open(file).unwrap();
        assert!(!is_this_users(file.as_handle()).unwrap());
    }
}
