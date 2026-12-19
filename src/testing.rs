//! What the unit tests share.

use std::path::{Path, PathBuf};

/// A unit test's scratch directory: fresh when made, removed when the test
/// passes, and kept and named when it fails, as the e2e suites keep theirs
/// (`tests/support`). A hand-rolled directory removed by the test's last
/// line was left behind, unnamed, by every failing assertion before it.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    /// `trekr-<label>-<pid>` under the temp directory, emptied.
    pub(crate) fn new(label: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("trekr-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("make a scratch directory");
        Scratch(dir)
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for Scratch {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("a test failed: its scratch is kept at {}", self.0.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scratch_is_removed_when_its_test_passes_and_kept_when_it_fails() {
        let passed = Scratch::new("scratch-passed");
        let path = passed.to_path_buf();
        assert!(path.is_dir());
        drop(passed);
        assert!(!path.exists());

        let failed = crate::stack::spawn(|| {
            let scratch = Scratch::new("scratch-failed");
            let path = scratch.to_path_buf();
            std::panic::panic_any(path);
        })
        .join()
        .expect_err("the thread panicked");
        let path = failed.downcast::<PathBuf>().expect("its scratch");
        assert!(path.is_dir(), "kept");
        let _ = std::fs::remove_dir_all(*path);
    }
}
