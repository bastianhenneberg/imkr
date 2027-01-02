//! Folders for the tests.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a server that was told to end may still write into its folder.
const PATIENCE: Duration = Duration::from_secs(5);

/// A folder that goes with the test, also when the test fails.
pub struct TestDir(PathBuf);

/// An empty folder for the test `name`. Hold it as long as it is needed.
#[must_use]
pub fn testdir(name: &str) -> TestDir {
    let name = format!("imkr-desktop-{}-{name}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir(&dir).expect("a folder for the test");
    TestDir(dir)
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let until = Instant::now() + PATIENCE;
        while let Err(why) = std::fs::remove_dir_all(&self.0) {
            if Instant::now() > until {
                // A test that failed has its own reason to tell.
                assert!(
                    std::thread::panicking(),
                    "{} stays: {why}",
                    self.0.display()
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

mod tests {
    use super::testdir;
    use std::panic::{catch_unwind, resume_unwind};

    #[test]
    fn a_folder_goes_with_its_test_also_when_that_fails() {
        for fails in [false, true] {
            let mut was = None;
            let test = std::panic::AssertUnwindSafe(|| {
                let dir = testdir("goes");
                std::fs::create_dir(dir.join("in it")).unwrap();
                std::fs::write(dir.join("in it/file"), "").unwrap();
                was = Some(dir.to_path_buf());
                if fails {
                    resume_unwind(Box::new("the test failed"));
                }
            });
            assert_eq!(catch_unwind(test).is_err(), fails);
            let was = was.unwrap();
            assert!(!was.exists(), "{} stays", was.display());
        }
    }
}
