//! COM on a thread of ours, for the Windows captures that go through it.
#![allow(unsafe_code)] // Win32; each block says why it is sound.

use std::marker::PhantomData;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

/// COM on this thread until dropped.
pub(super) struct Com {
    entered: bool,
    /// COM is left on the thread that entered it.
    _this_thread: PhantomData<*const ()>,
}

impl Com {
    pub(super) fn enter() -> Com {
        // SAFETY: the documented call; matched by `CoUninitialize` where it succeeded.
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com {
            // It fails where something else on this thread chose the other threading
            // model: COM is there then, and what we use works under either.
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
