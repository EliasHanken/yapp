//! Knowing when a camera is really closed. Letting go of one isn't it: the system may take
//! a moment to open or close a camera, on a thread of its own, and its light is on until
//! it's done. So whatever may still have a camera open holds a [`CameraHold`], and the app
//! says "off" only once the last of them is gone ([`CameraClosed`]).

use std::sync::Arc;

use tokio_util::sync::{CancellationToken, DropGuard};

/// Held for as long as a camera is open, or may still come to be. Clones hold the same one.
#[derive(Debug, Clone)]
pub struct CameraHold {
    closed: CameraClosed,
    _guard: Arc<Guard>,
}

#[derive(Debug)]
struct Guard {
    /// Says it's closed when dropped.
    _tells: DropGuard,
    _outer: Option<CameraHold>,
}

impl CameraHold {
    pub fn new() -> Self {
        Self::made(None)
    }

    /// A hold on one camera of what this one is held for: it hears of its own closing, and
    /// keeps this one until then.
    pub fn within(&self) -> Self {
        Self::made(Some(self.clone()))
    }

    fn made(outer: Option<CameraHold>) -> Self {
        let token = CancellationToken::new();
        CameraHold {
            closed: CameraClosed(token.clone()),
            _guard: Arc::new(Guard {
                _tells: token.drop_guard(),
                _outer: outer,
            }),
        }
    }

    /// Hears when this and all its clones are gone.
    pub fn closed(&self) -> CameraClosed {
        self.closed.clone()
    }
}

impl Default for CameraHold {
    fn default() -> Self {
        Self::new()
    }
}

/// Says when a camera is closed, and can't open any more.
#[derive(Debug, Clone)]
pub struct CameraClosed(CancellationToken);

impl CameraClosed {
    /// Returns once it's closed.
    pub async fn wait(self) {
        self.0.cancelled_owned().await;
    }

    pub fn is_closed(&self) -> bool {
        self.0.is_cancelled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_is_closed_once_the_last_hold_on_it_is_gone() {
        let hold = CameraHold::new();
        let (closed, other) = (hold.closed(), hold.clone());
        drop(hold);
        assert!(!closed.is_closed(), "another still holds it");
        drop(other);
        assert!(closed.is_closed());
    }

    #[test]
    fn a_hold_within_another_keeps_it_and_closes_by_itself() {
        let outer = CameraHold::new();
        let (first, second) = (outer.within(), outer.within());
        let (whole, one) = (outer.closed(), first.closed());
        drop((outer, first));
        assert!(one.is_closed() && !whole.is_closed());
        drop(second);
        assert!(whole.is_closed());
    }
}
