//! Locks that survive a panic.
//!
//! `lock().unwrap()` turns one panic into many: a thread that panics while
//! holding a lock poisons it, and every later `unwrap` on that lock panics
//! too — in the server that is the drawing loop, so one failed helper thread
//! ended the server and every pane and agent in it. The data behind these
//! locks stays usable after a panic (lists, maps, flags), so the guard is
//! taken back instead. The panic itself is still printed to the server's log.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

pub trait Recover<T: ?Sized> {
    /// The lock, poisoned or not.
    fn lock_ok(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Recover<T> for Mutex<T> {
    fn lock_ok(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub trait RecoverRw<T: ?Sized> {
    /// Read access, poisoned or not.
    fn read_ok(&self) -> RwLockReadGuard<'_, T>;
    /// Write access, poisoned or not.
    fn write_ok(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> RecoverRw<T> for RwLock<T> {
    fn read_ok(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_ok(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_while_holding_the_lock_does_not_end_its_next_users() {
        let shared = std::sync::Arc::new(Mutex::new(vec![1]));
        let held = shared.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("a helper thread fails");
        })
        .join();
        assert!(shared.is_poisoned());
        shared.lock_ok().push(2);
        assert_eq!(*shared.lock_ok(), vec![1, 2]);
    }
}
