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

    /// The source outside its test modules: `lock()` / `read()` / `write()`
    /// followed by `unwrap()` or `expect(` would panic on a poisoned lock.
    /// Checked across line breaks too, where rustfmt puts a long chain.
    #[test]
    fn no_lock_is_unwrapped_outside_tests() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "fixtures") {
                        files(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let mut sources = Vec::new();
        files(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut sources,
        );
        assert!(sources.len() > 50, "found only {} sources", sources.len());
        let mut found = Vec::new();
        for path in sources {
            let text = std::fs::read_to_string(&path).unwrap();
            let code = text
                .find("#[cfg(test)]\nmod tests")
                .map_or(text.as_str(), |end| &text[..end]);
            let squeezed: String = code.split_whitespace().collect();
            for call in [".lock()", ".read()", ".write()"] {
                for then in [".unwrap()", ".expect("] {
                    if squeezed.contains(&format!("{call}{then}")) {
                        found.push(format!("{}: {call}{then}", path.display()));
                    }
                }
            }
        }
        assert!(found.is_empty(), "use lock_ok/read_ok/write_ok: {found:#?}");
    }
}
