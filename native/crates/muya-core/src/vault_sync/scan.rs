//! Walk the vault into a manifest (PRD §6.2 Scan), applying the §6.1 exclusions.

use super::manifest::{add_supersedes, hash_file, mtime_ms, Entry, Manifest};
use super::path::{is_excluded, is_temp_name, RelPath};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

const STALE_TEMP: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
pub struct Limits {
    pub max_file_bytes: u64,
    pub max_files: usize,
    /// More local deletions than this in one round are refused unless the operator confirmed.
    pub max_deletes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_file_bytes: 200 * 1024 * 1024, max_files: 200_000, max_deletes: 50 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    TooLarge,
    Symlink,
    BadName,
    CaseCollision,
}

#[derive(Debug)]
pub struct ScanResult {
    pub manifest: Manifest,
    pub skipped: Vec<(String, SkipReason)>,
}

#[derive(Debug)]
pub enum ScanError {
    RootMissing,
    RootNotVault,
    TooManyFiles,
    Io(io::Error),
}

impl From<io::Error> for ScanError {
    fn from(e: io::Error) -> Self {
        ScanError::Io(e)
    }
}

/// Paths that share a `fold_key` with another path in the set.
pub(crate) fn colliding<'a>(paths: impl Iterator<Item = &'a RelPath>) -> BTreeSet<RelPath> {
    let mut groups: BTreeMap<String, Vec<&RelPath>> = BTreeMap::new();
    for p in paths {
        groups.entry(p.fold_key()).or_default().push(p);
    }
    groups.into_values().filter(|g| g.len() > 1).flatten().cloned().collect()
}

pub fn scan(root: &Path, prev: &Manifest, limits: &Limits) -> Result<ScanResult, ScanError> {
    let meta = match std::fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ScanError::RootMissing),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() || !root.join(".obsidian").is_dir() {
        return Err(ScanError::RootNotVault);
    }
    let mut acc = Acc { found: BTreeMap::new(), unsynced: BTreeSet::new(), skipped: Vec::new() };
    walk(root, "", prev, limits, &mut acc)?;
    let Acc { mut found, mut unsynced, mut skipped } = acc;
    for p in colliding(found.keys()) {
        found.remove(&p);
        skipped.push((p.to_string(), SkipReason::CaseCollision));
        unsynced.insert(p);
    }
    Ok(ScanResult { manifest: Manifest { entries: found, unsynced }, skipped })
}

struct Acc {
    found: BTreeMap<RelPath, Entry>,
    unsynced: BTreeSet<RelPath>,
    skipped: Vec<(String, SkipReason)>,
}

impl Acc {
    /// Skipped but present: a peer must not read the path as deleted. An unparsable name has no key to remember.
    fn skip(&mut self, key: String, why: SkipReason) {
        if let Ok(p) = RelPath::parse(&key) {
            self.unsynced.insert(p);
        }
        self.skipped.push((key, why));
    }
}

fn walk(dir: &Path, rel: &str, prev: &Manifest, limits: &Limits, acc: &mut Acc) -> Result<(), ScanError> {
    for ent in std::fs::read_dir(dir)? {
        let ent = ent?;
        let os_name = ent.file_name();
        let Some(name) = os_name.to_str() else {
            acc.skipped.push((format!("{rel}{}", os_name.to_string_lossy()), SkipReason::BadName));
            continue;
        };
        let ft = ent.file_type()?;
        let key = format!("{rel}{name}");
        if ft.is_dir() {
            if !name.starts_with('.') {
                walk(&ent.path(), &format!("{key}/"), prev, limits, acc)?;
            }
            continue;
        }
        if is_temp_name(name) {
            remove_if_stale(&ent.path());
            continue;
        }
        if ft.is_symlink() {
            if !name.starts_with('.') {
                acc.skip(key, SkipReason::Symlink);
            }
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let Ok(p) = RelPath::parse(&key) else {
            acc.skipped.push((key, SkipReason::BadName));
            continue;
        };
        if is_excluded(&p) {
            continue;
        }
        let meta = ent.metadata()?;
        if meta.len() > limits.max_file_bytes {
            acc.skip(key, SkipReason::TooLarge);
            continue;
        }
        if acc.found.len() >= limits.max_files {
            return Err(ScanError::TooManyFiles);
        }
        let mtime = mtime_ms(&meta);
        let reuse = prev.entries.get(&p).filter(|e| e.size == meta.len() && e.mtime_ms == mtime);
        let entry = match reuse {
            Some(e) => e.clone(),
            None => {
                let hash = hash_file(&ent.path())?;
                let mut supersedes = Vec::new();
                for h in prev.entries.get(&p).filter(|e| e.hash == hash).iter().flat_map(|e| e.supersedes.iter()) {
                    add_supersedes(&mut supersedes, h);
                }
                Entry { hash, size: meta.len(), mtime_ms: mtime, supersedes }
            }
        };
        acc.found.insert(p, entry);
    }
    Ok(())
}

fn remove_if_stale(path: &Path) {
    let old = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age > STALE_TEMP);
    if old {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn vault() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join(".obsidian")).unwrap();
        d
    }

    fn put(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }

    fn rp(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    fn do_scan(root: &Path, prev: &Manifest) -> ScanResult {
        scan(root, prev, &Limits::default()).unwrap()
    }

    #[test]
    fn scan_hashes_and_excludes() {
        let v = vault();
        put(v.path(), "a.md", b"hello");
        put(v.path(), "sub/b.png", b"png");
        put(v.path(), ".obsidian/app.json", b"{}");
        put(v.path(), ".trash/x.md", b"x");
        put(v.path(), "sub/.DS_Store", b"x");
        let r = do_scan(v.path(), &Manifest::default());
        let keys: Vec<_> = r.manifest.entries.keys().map(|k| k.as_str().to_string()).collect();
        assert_eq!(keys, ["a.md", "sub/b.png"]);
        assert_eq!(r.manifest.entries[&rp("a.md")].hash, super::super::manifest::sha256_hex(b"hello"));
        assert_eq!(r.manifest.entries[&rp("a.md")].size, 5);
        assert!(r.skipped.is_empty());
    }

    #[test]
    fn scan_reuses_hash_when_size_and_mtime_match() {
        let v = vault();
        put(v.path(), "a.md", b"aaaa");
        let first = do_scan(v.path(), &Manifest::default());
        let mtime = fs::metadata(v.path().join("a.md")).unwrap().modified().unwrap();
        fs::write(v.path().join("a.md"), b"bbbb").unwrap();
        fs::File::options().write(true).open(v.path().join("a.md")).unwrap().set_modified(mtime).unwrap();
        let second = do_scan(v.path(), &first.manifest);
        assert_eq!(second.manifest.entries[&rp("a.md")].hash, first.manifest.entries[&rp("a.md")].hash);
    }

    #[test]
    fn rehashes_when_mtime_changes() {
        let v = vault();
        put(v.path(), "a.md", b"aaaa");
        let first = do_scan(v.path(), &Manifest::default());
        let mtime = fs::metadata(v.path().join("a.md")).unwrap().modified().unwrap();
        fs::write(v.path().join("a.md"), b"bbbb").unwrap();
        fs::File::options()
            .write(true)
            .open(v.path().join("a.md"))
            .unwrap()
            .set_modified(mtime + Duration::from_secs(5))
            .unwrap();
        let second = do_scan(v.path(), &first.manifest);
        assert_ne!(second.manifest.entries[&rp("a.md")].hash, first.manifest.entries[&rp("a.md")].hash);
    }

    #[test]
    fn scan_skips_symlink_and_oversize() {
        let v = vault();
        put(v.path(), "big.bin", &[0u8; 64]);
        put(v.path(), "ok.md", b"ok");
        let outside = tempfile::tempdir().unwrap();
        put(outside.path(), "secret.md", b"s");
        std::os::unix::fs::symlink(outside.path().join("secret.md"), v.path().join("link.md")).unwrap();
        std::os::unix::fs::symlink(outside.path(), v.path().join("linkdir")).unwrap();
        let limits = Limits { max_file_bytes: 10, ..Limits::default() };
        let r = scan(v.path(), &Manifest::default(), &limits).unwrap();
        let keys: Vec<_> = r.manifest.entries.keys().map(|k| k.as_str().to_string()).collect();
        assert_eq!(keys, ["ok.md"]);
        let unsynced: Vec<_> = r.manifest.unsynced.iter().map(|p| p.to_string()).collect();
        assert_eq!(unsynced, ["big.bin", "link.md", "linkdir"]);
        let mut sk = r.skipped.clone();
        sk.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            sk,
            [
                ("big.bin".to_string(), SkipReason::TooLarge),
                ("link.md".to_string(), SkipReason::Symlink),
                ("linkdir".to_string(), SkipReason::Symlink),
            ]
        );
    }

    #[test]
    fn scan_ignores_dotfiles_entirely() {
        let v = vault();
        put(v.path(), ".hidden.md", b"h");
        put(v.path(), "notes/.gitattributes", b"g");
        put(v.path(), "ok.md", b"ok");
        let r = do_scan(v.path(), &Manifest::default());
        let keys: Vec<_> = r.manifest.entries.keys().map(|k| k.as_str().to_string()).collect();
        assert_eq!(keys, ["ok.md"]);
        assert!(r.manifest.unsynced.is_empty() && r.skipped.is_empty());
    }

    #[test]
    fn scan_reports_case_collision() {
        let v = vault();
        put(v.path(), "Note.md", b"upper");
        let probe = fs::OpenOptions::new().write(true).create_new(true).open(v.path().join("note.md"));
        if probe.is_err() {
            eprintln!("SKIPPED scan_reports_case_collision: case-insensitive volume, fixture cannot be created");
            return;
        }
        put(v.path(), "ok.md", b"ok");
        let r = do_scan(v.path(), &Manifest::default());
        let keys: Vec<_> = r.manifest.entries.keys().map(|k| k.as_str().to_string()).collect();
        assert_eq!(keys, ["ok.md"]);
        assert_eq!(r.skipped.iter().filter(|(_, why)| *why == SkipReason::CaseCollision).count(), 2);
    }

    #[test]
    fn collision_logic_by_fold_key() {
        let paths = [rp("Note.md"), rp("note.md"), rp("other.md"), rp("D/\u{e9}.md"), rp("d/e\u{301}.md")];
        let hit: Vec<_> = colliding(paths.iter()).into_iter().map(|p| p.to_string()).collect();
        assert_eq!(hit, ["D/\u{e9}.md", "Note.md", "d/\u{e9}.md", "note.md"]);
    }

    #[test]
    fn scan_root_missing_or_not_vault() {
        let d = tempfile::tempdir().unwrap();
        let missing = d.path().join("nope");
        assert!(matches!(scan(&missing, &Manifest::default(), &Limits::default()), Err(ScanError::RootMissing)));
        assert!(matches!(scan(d.path(), &Manifest::default(), &Limits::default()), Err(ScanError::RootNotVault)));
    }

    #[test]
    fn scan_fails_over_file_limit() {
        let v = vault();
        put(v.path(), "a.md", b"a");
        put(v.path(), "b.md", b"b");
        let limits = Limits { max_files: 1, ..Limits::default() };
        assert!(matches!(scan(v.path(), &Manifest::default(), &limits), Err(ScanError::TooManyFiles)));
    }

    #[test]
    fn interrupted_apply_temp_is_ignored_and_stale_one_cleaned() {
        let v = vault();
        put(v.path(), "a.md", b"a");
        put(v.path(), ".muya-sync-fresh.tmp", b"half");
        put(v.path(), "sub/.muya-sync-old.tmp", b"half");
        let old = SystemTime::now() - Duration::from_secs(2 * 3600);
        fs::File::options().write(true).open(v.path().join("sub/.muya-sync-old.tmp")).unwrap().set_modified(old).unwrap();
        let r = do_scan(v.path(), &Manifest::default());
        assert_eq!(r.manifest.entries.len(), 1);
        assert!(v.path().join(".muya-sync-fresh.tmp").exists());
        assert!(!v.path().join("sub/.muya-sync-old.tmp").exists());
    }

    #[test]
    fn save_is_atomic_and_roundtrips() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("state/manifest.json");
        assert!(Manifest::load(&path).unwrap().entries.is_empty());
        let mut m = Manifest::default();
        m.entries.insert(
            rp("a.md"),
            Entry { hash: "a".repeat(64), size: 1, mtime_ms: 2, supersedes: vec!["b".repeat(64)] },
        );
        m.save(&path).unwrap();
        assert_eq!(Manifest::load(&path).unwrap(), m);
        let names: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["manifest.json"], "no temp file left behind");
        fs::write(&path, b"{not json").unwrap();
        assert!(Manifest::load(&path).is_err(), "a corrupt manifest is an error, not empty");
    }
}
