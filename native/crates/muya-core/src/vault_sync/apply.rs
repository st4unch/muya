//! Write and delete vault files safely: temp file, re-check, stash the old version, then replace (PRD §6.2 Apply).

use super::manifest::{hash_file, mtime_ms, sha256_hex, Entry};
use super::path::{resolve_in, PathError, RelPath};
use super::versions::{Stashed, Versions};
use chrono::{DateTime, Utc};
use std::fmt;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum ApplyError {
    /// The local file is not what the plan was made against; re-plan the path.
    LocalChanged,
    Path(PathError),
    Io(io::Error),
}

impl From<PathError> for ApplyError {
    fn from(e: PathError) -> Self {
        ApplyError::Path(e)
    }
}

impl From<io::Error> for ApplyError {
    fn from(e: io::Error) -> Self {
        ApplyError::Io(e)
    }
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::LocalChanged => f.write_str("local file changed since planning"),
            ApplyError::Path(e) => e.fmt(f),
            ApplyError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ApplyError {}

/// `Some(hash)` of the regular file at `target`, `None` if nothing is there.
fn current_hash(target: &Path) -> Result<Option<String>, ApplyError> {
    match std::fs::symlink_metadata(target) {
        Ok(m) if m.is_file() => Ok(Some(hash_file(target)?)),
        Ok(_) => Err(ApplyError::LocalChanged),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Size and mtime of the target, to notice an edit between the hash check and the rename.
fn snapshot(target: &Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::symlink_metadata(target).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Drops a stash copy whose original turned out to have changed.
fn discard(stashed: &Option<Stashed>) {
    if let Some(s) = stashed {
        let _ = std::fs::remove_file(&s.path);
    }
}

/// A temp file ready to replace the target, with the old version already stashed.
struct Staged {
    target: PathBuf,
    tmp: PathBuf,
    stashed: Option<Stashed>,
    bytes_hash: String,
    seen: Option<(u64, std::time::SystemTime)>,
}

/// `expect` is the local entry the plan was made against; `None` means the file must not exist.
pub fn write_file(
    root: &Path,
    p: &RelPath,
    bytes: &[u8],
    expect: Option<&Entry>,
    v: &Versions,
    now: DateTime<Utc>,
) -> Result<Entry, ApplyError> {
    let staged = stage(root, p, bytes, expect, v, now)?;
    commit(staged)
}

fn stage(
    root: &Path,
    p: &RelPath,
    bytes: &[u8],
    expect: Option<&Entry>,
    v: &Versions,
    now: DateTime<Utc>,
) -> Result<Staged, ApplyError> {
    let target = resolve_in(root, p)?;
    let parent = target.parent().expect("a resolved vault path has a parent");
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".muya-sync-{:016x}.tmp", rand::random::<u64>()));
    let result = fill_and_stash(&target, &tmp, root, p, bytes, expect, v, now);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn fill_and_stash(
    target: &Path,
    tmp: &Path,
    root: &Path,
    p: &RelPath,
    bytes: &[u8],
    expect: Option<&Entry>,
    v: &Versions,
    now: DateTime<Utc>,
) -> Result<Staged, ApplyError> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).custom_flags(libc::O_NOFOLLOW).open(tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    let seen = snapshot(target);
    let on_disk = current_hash(target)?;
    if on_disk.as_deref() != expect.map(|e| e.hash.as_str()) {
        return Err(ApplyError::LocalChanged);
    }
    let stashed = if on_disk.is_some() { Some(v.stash(root, p, now)?) } else { None };
    // The copy is what gets versioned; if it is not the planned bytes the file moved on while copying.
    if let (Some(s), Some(e)) = (&stashed, expect) {
        if s.hash != e.hash {
            discard(&stashed);
            return Err(ApplyError::LocalChanged);
        }
    }
    Ok(Staged { target: target.to_path_buf(), tmp: tmp.to_path_buf(), stashed, bytes_hash: sha256_hex(bytes), seen })
}

fn commit(s: Staged) -> Result<Entry, ApplyError> {
    if snapshot(&s.target) != s.seen {
        let _ = std::fs::remove_file(&s.tmp);
        discard(&s.stashed);
        return Err(ApplyError::LocalChanged);
    }
    std::fs::rename(&s.tmp, &s.target)?;
    let meta = std::fs::metadata(&s.target)?;
    Ok(Entry { hash: s.bytes_hash, size: meta.len(), mtime_ms: mtime_ms(&meta), supersedes: Vec::new() })
}

pub fn delete_file(root: &Path, p: &RelPath, expect: &Entry, v: &Versions, now: DateTime<Utc>) -> Result<(), ApplyError> {
    let target = resolve_in(root, p)?;
    let seen = snapshot(&target);
    if current_hash(&target)?.as_deref() != Some(expect.hash.as_str()) {
        return Err(ApplyError::LocalChanged);
    }
    let stashed = Some(v.stash(root, p, now)?);
    if stashed.as_ref().is_some_and(|s| s.hash != expect.hash) || snapshot(&target) != seen {
        discard(&stashed);
        return Err(ApplyError::LocalChanged);
    }
    std::fs::remove_file(&target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::fs;
    use std::path::PathBuf;

    struct Fx {
        _d: tempfile::TempDir,
        root: PathBuf,
        versions: Versions,
        vdir: PathBuf,
    }

    fn fx() -> Fx {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("vault");
        fs::create_dir_all(&root).unwrap();
        let vdir = d.path().join("versions");
        Fx { versions: Versions::new(vdir.clone(), None), vdir, root, _d: d }
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 19, 10, 0, 0).unwrap()
    }

    fn rp(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    fn entry_of(bytes: &[u8]) -> Entry {
        Entry { hash: sha256_hex(bytes), size: bytes.len() as u64, mtime_ms: 0, supersedes: vec![] }
    }

    fn no_temp_files(dir: &Path) -> bool {
        fs::read_dir(dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(".muya-sync-"))
    }

    #[test]
    fn write_new_creates_parents() {
        let f = fx();
        let e = write_file(&f.root, &rp("a/b/c.md"), b"hi", None, &f.versions, now()).unwrap();
        assert_eq!(fs::read(f.root.join("a/b/c.md")).unwrap(), b"hi");
        assert_eq!(e.hash, sha256_hex(b"hi"));
        assert_eq!(e.size, 2);
        assert!(no_temp_files(&f.root.join("a/b")));
    }

    #[test]
    fn write_over_existing_stashes_old_version() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"old").unwrap();
        write_file(&f.root, &rp("a.md"), b"new", Some(&entry_of(b"old")), &f.versions, now()).unwrap();
        assert_eq!(fs::read(f.root.join("a.md")).unwrap(), b"new");
        assert_eq!(fs::read(f.vdir.join("20261219-100000/a.md")).unwrap(), b"old");
    }

    #[test]
    fn write_refuses_when_local_changed() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"edited after planning").unwrap();
        let r = write_file(&f.root, &rp("a.md"), b"new", Some(&entry_of(b"planned")), &f.versions, now());
        assert!(matches!(r, Err(ApplyError::LocalChanged)));
        assert_eq!(fs::read(f.root.join("a.md")).unwrap(), b"edited after planning");
        assert!(no_temp_files(&f.root));
        assert!(!f.vdir.exists());
    }

    #[test]
    fn write_refuses_when_file_appeared() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"surprise").unwrap();
        let r = write_file(&f.root, &rp("a.md"), b"new", None, &f.versions, now());
        assert!(matches!(r, Err(ApplyError::LocalChanged)));
        assert_eq!(fs::read(f.root.join("a.md")).unwrap(), b"surprise");
        assert!(no_temp_files(&f.root));
    }

    #[test]
    fn delete_stashes() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"bye").unwrap();
        delete_file(&f.root, &rp("a.md"), &entry_of(b"bye"), &f.versions, now()).unwrap();
        assert!(!f.root.join("a.md").exists());
        assert_eq!(fs::read(f.vdir.join("20261219-100000/a.md")).unwrap(), b"bye");
    }

    #[test]
    fn delete_refuses_when_local_changed() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"edited").unwrap();
        let r = delete_file(&f.root, &rp("a.md"), &entry_of(b"planned"), &f.versions, now());
        assert!(matches!(r, Err(ApplyError::LocalChanged)));
        assert_eq!(fs::read(f.root.join("a.md")).unwrap(), b"edited");
        let gone = delete_file(&f.root, &rp("missing.md"), &entry_of(b"x"), &f.versions, now());
        assert!(matches!(gone, Err(ApplyError::LocalChanged)));
    }

    #[test]
    fn two_stashes_in_one_second_do_not_overwrite_each_other() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"v1").unwrap();
        write_file(&f.root, &rp("a.md"), b"v2", Some(&entry_of(b"v1")), &f.versions, now()).unwrap();
        delete_file(&f.root, &rp("a.md"), &entry_of(b"v2"), &f.versions, now()).unwrap();
        assert_eq!(fs::read(f.vdir.join("20261219-100000/a.md")).unwrap(), b"v1");
        assert_eq!(fs::read(f.vdir.join("20261219-100000-1/a.md")).unwrap(), b"v2");
    }

    #[test]
    fn write_refuses_when_changed_before_rename() {
        let f = fx();
        fs::write(f.root.join("a.md"), b"planned").unwrap();
        let staged = stage(&f.root, &rp("a.md"), b"new", Some(&entry_of(b"planned")), &f.versions, now()).unwrap();
        fs::write(f.root.join("a.md"), b"edited between stash and rename").unwrap();
        let r = commit(staged);
        assert!(matches!(r, Err(ApplyError::LocalChanged)));
        assert_eq!(fs::read(f.root.join("a.md")).unwrap(), b"edited between stash and rename");
        assert!(no_temp_files(&f.root));
    }

    #[test]
    fn write_refuses_symlinked_parent() {
        let f = fx();
        let elsewhere = f._d.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, f.root.join("link")).unwrap();
        let r = write_file(&f.root, &rp("link/a.md"), b"x", None, &f.versions, now());
        assert!(matches!(r, Err(ApplyError::Path(PathError::Symlink))));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing written at the link target");
    }
}
