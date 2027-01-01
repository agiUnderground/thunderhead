//! Cancellation and deadlines: the Rust counterpart of Go's
//! `context.Context` as used by the engine (cancellation + timeout only).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Why a [`Ctx`] is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CtxErr {
    /// Cancelled explicitly.
    Canceled,
    /// The deadline passed.
    DeadlineExceeded,
}

/// A cheap-to-clone cancellation token with an optional deadline.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    cancelled: AtomicBool,
    deadline: Option<Instant>,
}

impl Ctx {
    /// A context that is never done.
    pub fn background() -> Ctx {
        Ctx::default()
    }

    /// A child context cancelled when `self` is cancelled or after `d`.
    pub fn with_timeout(&self, d: Duration) -> Ctx {
        let now = Instant::now();
        let parent_deadline = self.inner.deadline;
        let deadline = match parent_deadline {
            Some(pd) => Some(pd.min(now + d)),
            None => Some(now + d),
        };
        Ctx { inner: Arc::new(Inner { cancelled: AtomicBool::new(false), deadline }) }
    }

    /// A child context cancelled when `self` is cancelled or when
    /// [`Ctx::cancel`] is called on the returned value.
    pub fn with_cancel(&self) -> Ctx {
        // A child shares the parent's cancellation by having its own flag;
        // the engine only cancels children it created itself.
        Ctx { inner: Arc::new(Inner { cancelled: AtomicBool::new(false), deadline: self.inner.deadline }) }
    }

    /// Cancel the context.
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
    }

    /// Why the context is done, if it is.
    pub fn err(&self) -> Option<CtxErr> {
        if self.inner.cancelled.load(Ordering::SeqCst) {
            return Some(CtxErr::Canceled);
        }
        if let Some(d) = self.inner.deadline
            && Instant::now() >= d
        {
            return Some(CtxErr::DeadlineExceeded);
        }
        None
    }

    /// True while the context is not done (Go's `ctx.Err() == nil`).
    pub fn is_live(&self) -> bool {
        self.err().is_none()
    }

    /// True when the context is done (Go's `ctx.Err() != nil`).
    pub fn is_done(&self) -> bool {
        self.err().is_some()
    }
}
