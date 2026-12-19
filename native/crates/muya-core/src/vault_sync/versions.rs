//! Version history: every file sync replaces or deletes is kept first (PRD G6, §6.2).

use super::path::{resolve_in, RelPath};
use chrono::{DateTime, NaiveDateTime, Utc};
use std::io;
use std::path::{Path, PathBuf};

const STAMP: &str = "%Y%m%d-%H%M%S";
const STAMP_LEN: usize = 15;

pub struct Stashed {
    pub path: PathBuf,
    pub hash: String,
}

pub struct Versions {
    dir: PathBuf,
    retention_days: Option<u32>,
}

impl Versions {
    pub fn new(dir: PathBuf, retention_days: Option<u32>) -> Versions {
        Versions { dir, retention_days }
    }

    /// Copies the current file to `<dir>/<stamp>/<path>`; the caller then replaces or removes the original,
    /// so a crash between the two never leaves the vault without the file.
    pub fn stash(&self, root: &Path, p: &RelPath, now: DateTime<Utc>) -> io::Result<Stashed> {
        let src = resolve_in(root, p).map_err(io::Error::other)?;
        let stamp = now.format(STAMP).to_string();
        // Two stashes of one path in the same second get separate snapshot folders.
        let mut dest = self.dir.join(&stamp).join(p.as_str());
        let mut n = 1;
        while dest.exists() {
            dest = self.dir.join(format!("{stamp}-{n}")).join(p.as_str());
            n += 1;
        }
        std::fs::create_dir_all(dest.parent().expect("joined path has a parent"))?;
        let mut from = super::manifest::open_nofollow(&src)?;
        let mut to = std::fs::OpenOptions::new().write(true).create_new(true).open(&dest)?;
        io::copy(&mut from, &mut to)?;
        let hash = super::manifest::hash_file(&dest)?;
        Ok(Stashed { path: dest, hash })
    }

    /// Removes snapshot folders older than the retention; returns how many.
    pub fn prune(&self, now: DateTime<Utc>) -> io::Result<usize> {
        let Some(days) = self.retention_days else { return Ok(0) };
        let cutoff = now.naive_utc() - chrono::Duration::days(i64::from(days));
        let rd = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut removed = 0;
        for ent in rd {
            let ent = ent?;
            let name = ent.file_name();
            let Some(stamp) = name.to_str().and_then(|n| n.get(..STAMP_LEN)) else { continue };
            let Ok(taken) = NaiveDateTime::parse_from_str(stamp, STAMP) else { continue };
            if taken < cutoff {
                std::fs::remove_dir_all(ent.path())?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn prune_removes_only_older_than_retention() {
        let d = tempfile::tempdir().unwrap();
        for s in ["20261001-120000", "20261201-120000/x", "20261215-120000-1", "not-a-stamp"] {
            std::fs::create_dir_all(d.path().join(s)).unwrap();
        }
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let v = Versions::new(d.path().to_path_buf(), Some(30));
        assert_eq!(v.prune(now).unwrap(), 1);
        assert!(!d.path().join("20261001-120000").exists());
        assert!(d.path().join("20261201-120000").exists());
        assert!(d.path().join("20261215-120000-1").exists());
        assert!(d.path().join("not-a-stamp").exists(), "foreign folders are left alone");
    }

    #[test]
    fn stash_returns_hash_of_copied_bytes() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("vault");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.md"), b"copied bytes").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let v = Versions::new(d.path().join("versions"), None);
        let s = v.stash(&root, &RelPath::parse("a.md").unwrap(), now).unwrap();
        assert_eq!(s.hash, super::super::manifest::sha256_hex(b"copied bytes"));
        assert_eq!(std::fs::read(&s.path).unwrap(), b"copied bytes");
    }

    #[test]
    fn stash_refuses_symlink_and_copies_nothing() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("vault");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(d.path().join("secret"), b"outside the vault").unwrap();
        std::os::unix::fs::symlink(d.path().join("secret"), root.join("a.md")).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let v = Versions::new(d.path().join("versions"), None);
        assert!(v.stash(&root, &RelPath::parse("a.md").unwrap(), now).is_err());
        assert!(!d.path().join("versions").exists());
    }

    #[test]
    fn prune_none_keeps_all() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("20200101-000000")).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        assert_eq!(Versions::new(d.path().to_path_buf(), None).prune(now).unwrap(), 0);
        assert!(d.path().join("20200101-000000").exists());
        assert_eq!(Versions::new(d.path().join("missing"), Some(1)).prune(now).unwrap(), 0);
    }
}
