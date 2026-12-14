//! Poison-tolerant mutex access helpers (audit S4).
//!
//! A thread that panics while holding a `Mutex` poisons it; the plain
//! `lock().unwrap()` pattern then panics every subsequent user, turning one
//! handler panic into a full crash-reboot of the control loop. These helpers
//! keep the (already consistent for our use cases) inner value accessible
//! instead, so a poisoned lock can no longer wedge or panic the main loop.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Extension trait: like `Mutex::lock().unwrap()`, but recovers from poisoning
/// by returning the (possibly partially updated) inner value.
pub trait MutexExt<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T>;
}

impl<T> MutexExt<T> for Mutex<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
