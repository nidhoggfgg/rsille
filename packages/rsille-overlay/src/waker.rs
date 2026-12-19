//! Cross-thread wakeup for an active [`crate::Session`].
#[cfg(any(unix, windows))]
use crate::sys;
#[cfg(any(unix, windows))]
use std::sync::{atomic::AtomicU64, Mutex};
use std::{
    fmt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[cfg(any(unix, windows))]
static NEXT_BINDING_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(any(unix, windows))]
struct BoundHandle {
    id: u64,
    handle: sys::WakeHandle,
}

struct WakeState {
    pending: AtomicBool,
    #[cfg(any(unix, windows))]
    handle: Mutex<Option<BoundHandle>>,
}

/// A thread-safe handle that wakes a running [`crate::Session`] immediately.
///
/// Create a `SessionWaker` before calling [`crate::Session::run`], attach it
/// with [`crate::Session::waker`], and clone it into background threads (such
/// as IPC hook listeners, file watchers, or [`crate::Session::run_with_input`]
/// producers). Calling [`Self::wake`] interrupts the session's poll wait so the
/// overlay redraws or forwards queued input without waiting for the 100 ms
/// tick.
///
/// Repeated calls coalesce safely, and calls made before [`crate::Session::run`]
/// binds the waker are remembered and delivered once the session starts.
#[derive(Clone)]
pub struct SessionWaker {
    state: Arc<WakeState>,
}

impl Default for SessionWaker {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SessionWaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionWaker")
            .field("pending", &self.state.pending.load(Ordering::Relaxed))
            .finish()
    }
}

impl SessionWaker {
    /// Create a new waker that can be cloned across threads and attached to a
    /// [`crate::Session`].
    pub fn new() -> Self {
        Self {
            state: Arc::new(WakeState {
                pending: AtomicBool::new(false),
                #[cfg(any(unix, windows))]
                handle: Mutex::new(None),
            }),
        }
    }

    /// Wake the attached session's event loop immediately.
    ///
    /// This method is thread-safe, coalesces multiple calls, and retains a
    /// pending wake when called before [`crate::Session::run`] starts.
    pub fn wake(&self) {
        #[cfg(any(unix, windows))]
        {
            // Hold the handle lock while publishing `pending` and signalling so
            // `bind` and `Drop` cannot race with or outlive the OS handle.
            let guard = self
                .state
                .handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.state.pending.store(true, Ordering::Release);
            if let Some(bound) = guard.as_ref() {
                bound.handle.signal();
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            self.state.pending.store(true, Ordering::Release);
        }
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn bind(&self, handle: sys::WakeHandle) -> WakeBinding {
        let id = NEXT_BINDING_ID.fetch_add(1, Ordering::Relaxed);
        let mut guard = self
            .state
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.state.pending.load(Ordering::Acquire) {
            handle.signal();
        }
        *guard = Some(BoundHandle { id, handle });
        WakeBinding {
            state: Arc::clone(&self.state),
            id,
        }
    }

    #[cfg(unix)]
    pub(crate) fn clear_pending(&self) {
        self.state.pending.store(false, Ordering::Release);
    }

    #[cfg(windows)]
    pub(crate) fn take_pending(&self) -> bool {
        self.state.pending.swap(false, Ordering::AcqRel)
    }

    #[cfg(test)]
    pub(crate) fn is_pending(&self) -> bool {
        self.state.pending.load(Ordering::Acquire)
    }
}

#[cfg(any(unix, windows))]
pub(crate) struct WakeBinding {
    state: Arc<WakeState>,
    id: u64,
}

#[cfg(any(unix, windows))]
impl Drop for WakeBinding {
    fn drop(&mut self) {
        let mut guard = self
            .state
            .handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.as_ref().is_some_and(|bound| bound.id == self.id) {
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn assert_send_sync_clone_debug<T: Send + Sync + Clone + fmt::Debug>() {}

    #[test]
    fn session_waker_traits_and_session_clone() {
        assert_send_sync_clone_debug::<SessionWaker>();
        let waker = SessionWaker::default();
        assert!(!waker.is_pending());
        waker.wake();
        assert!(waker.is_pending());
        let session = Session::new().waker(waker.clone());
        let cloned = session.clone();
        assert!(format!("{cloned:?}").contains("SessionWaker"));
    }
}
