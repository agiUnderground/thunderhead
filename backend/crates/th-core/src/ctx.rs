//! Cancellation and deadlines: the Rust counterpart of Go's
//! `context.Context` as used by the engine (cancellation + timeout only).
//!
//! Like Go's `context.WithCancel` / `context.WithTimeout`, a child context
//! is cancelled when its parent is: a task's context being cancelled cancels
//! every derived context (for example the 12 second timeout around an LLM
//! call), so nothing derived from a cancelled task keeps running.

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
    /// The parent context this one was derived from (Go's `parentCancelCtx`):
    /// a parent that is done makes this context done with the parent's error.
    parent: Option<Arc<Inner>>,
}

impl Inner {
    /// Why this context is done, checking the parent chain too.
    #[inline]
    fn err(&self) -> Option<CtxErr> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Some(CtxErr::Canceled);
        }
        if let Some(parent) = &self.parent
            && let Some(e) = parent.err()
        {
            return Some(e);
        }
        if let Some(d) = self.deadline
            && Instant::now() >= d
        {
            return Some(CtxErr::DeadlineExceeded);
        }
        None
    }
}

impl Ctx {
    /// A context that is never done.
    pub fn background() -> Ctx {
        Ctx::default()
    }

    /// A child context cancelled when `self` is cancelled, when
    /// [`Ctx::cancel`] is called on the returned value, or after `d`.
    pub fn with_timeout(&self, d: Duration) -> Ctx {
        let now = Instant::now();
        let parent_deadline = self.inner.deadline;
        let deadline = match parent_deadline {
            Some(pd) => Some(pd.min(now + d)),
            None => Some(now + d),
        };
        Ctx {
            inner: Arc::new(Inner {
                cancelled: AtomicBool::new(false),
                deadline,
                parent: Some(Arc::clone(&self.inner)),
            }),
        }
    }

    /// A child context cancelled when `self` is cancelled or when
    /// [`Ctx::cancel`] is called on the returned value (Go's
    /// `context.WithCancel`).
    pub fn with_cancel(&self) -> Ctx {
        Ctx {
            inner: Arc::new(Inner {
                cancelled: AtomicBool::new(false),
                deadline: self.inner.deadline,
                parent: Some(Arc::clone(&self.inner)),
            }),
        }
    }

    /// Cancel the context.
    #[inline]
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::SeqCst);
    }

    /// Why the context is done, if it is.
    #[inline]
    pub fn err(&self) -> Option<CtxErr> {
        self.inner.err()
    }

    /// True while the context is not done (Go's `ctx.Err() == nil`).
    #[inline]
    pub fn is_live(&self) -> bool {
        self.err().is_none()
    }

    /// True when the context is done (Go's `ctx.Err() != nil`).
    #[inline]
    pub fn is_done(&self) -> bool {
        self.err().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_is_live() {
        let c = Ctx::background();
        assert_eq!(c.err(), None);
        assert!(c.is_live());
        assert!(!c.is_done());
    }

    #[test]
    fn cancel_is_seen_by_clones() {
        let c = Ctx::background().with_cancel();
        let child = c.clone();
        c.cancel();
        assert_eq!(child.err(), Some(CtxErr::Canceled));
        assert!(child.is_done());
    }

    #[test]
    fn parent_cancel_propagates_to_timeout_and_cancel_children() {
        let parent = Ctx::background().with_cancel();
        let timeout_child = parent.with_timeout(Duration::from_secs(60));
        let cancel_child = timeout_child.with_cancel();
        assert!(cancel_child.is_live());
        parent.cancel();
        assert_eq!(timeout_child.err(), Some(CtxErr::Canceled));
        assert_eq!(cancel_child.err(), Some(CtxErr::Canceled));
    }

    #[test]
    fn timeout_deadline_exceeded_propagates_to_child() {
        let parent = Ctx::background().with_timeout(Duration::from_millis(5));
        let child = parent.with_cancel();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(parent.err(), Some(CtxErr::DeadlineExceeded));
        assert_eq!(child.err(), Some(CtxErr::DeadlineExceeded));
    }

    #[test]
    fn child_cancel_does_not_cancel_parent() {
        let parent = Ctx::background();
        let child = parent.with_cancel();
        child.cancel();
        assert_eq!(child.err(), Some(CtxErr::Canceled));
        assert!(parent.is_live());
    }

    #[test]
    fn timeout_expires() {
        let c = Ctx::background().with_timeout(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(c.err(), Some(CtxErr::DeadlineExceeded));
    }
}
