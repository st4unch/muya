//! Where the vault and the files next to it live. One folder holds them all, so a test that names a folder names every file.

use std::path::{Path, PathBuf};

#[cfg(not(test))]
pub(super) const VAULT: &str = "muya-ssh-vault.enc";
pub(super) const LOCK: &str = "muya-ssh-vault.lock";
pub(super) const MARKER: &str = "muya-ssh-vault.superseded.json";
pub(super) const DAMAGED_MARKER: &str = "muya-ssh-vault.superseded.damaged.json";
pub(super) const TOUCH_ID: &str = "muya-vault-touchid.json";
pub(super) const PREFS: &str = "muya-vault-prefs.json";
/// The one temporary name, used only while the process lock is held: a leftover is overwritten by the next write.
pub(super) const TEMPORARY: &str = ".muya-ssh-vault.next";

pub(super) fn beside(vault: &Path, name: &str) -> PathBuf {
    vault.with_file_name(name)
}

#[cfg(test)]
pub(super) fn default_vault() -> Result<PathBuf, String> {
    Ok(super::TEST_STORE_PATH.with(|p| p.borrow().clone()).expect("a test must name its own vault folder"))
}

#[cfg(not(test))]
pub(super) fn default_vault() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    #[cfg(feature = "test-hooks")]
    refuse_real_home(Path::new(&home));
    Ok(Path::new(&home).join(".claude").join(VAULT))
}

/// A test build must never open the operator's own vault, so it stops where `HOME` is the one of the account.
#[cfg(any(test, feature = "test-hooks"))]
pub(super) fn refuse_real_home(home: &Path) {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: the returned record is read before anything else of this thread could ask for another one.
    let real = unsafe {
        let user = libc::getpwuid(libc::getuid());
        assert!(!user.is_null() && !(*user).pw_dir.is_null(), "the account's home folder is unknown");
        PathBuf::from(std::ffi::OsStr::from_bytes(std::ffi::CStr::from_ptr((*user).pw_dir).to_bytes()))
    };
    let plain = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    assert!(plain(home) != plain(&real), "a test build must not use the real home folder");
}

/// Switches of the tests, as files in one folder next to the vault, so that a test reaches a daemon in another process too.
#[cfg(any(test, feature = "test-hooks"))]
pub(super) mod hooks {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    pub fn dir(vault: &Path) -> PathBuf {
        super::beside(vault, "MUYA_TEST_VAULT")
    }

    /// Stops here while `pause-<point>` exists and says so with `reached-<point>`; `panic-<point>` panics after that.
    pub fn point(vault: &Path, point: &str) {
        let dir = dir(vault);
        let pause = dir.join(format!("pause-{point}"));
        if pause.exists() {
            std::fs::write(dir.join(format!("reached-{point}")), "").unwrap();
        }
        let end = Instant::now() + Duration::from_secs(60);
        while pause.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!dir.join(format!("panic-{point}")).exists(), "test hook: panic at {point}");
    }

    pub fn fails(vault: &Path, step: &str) -> bool {
        dir(vault).join(format!("fail-{step}")).exists()
    }
}

#[cfg(not(any(test, feature = "test-hooks")))]
pub(super) mod hooks {
    use std::path::Path;

    #[inline(always)]
    pub fn point(_: &Path, _: &str) {}

    #[inline(always)]
    pub fn fails(_: &Path, _: &str) -> bool {
        false
    }
}
