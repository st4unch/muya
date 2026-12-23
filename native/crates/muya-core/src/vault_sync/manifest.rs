//! Per-device file manifest (PRD D5): path -> content hash, stored as JSON, written atomically.

use super::path::RelPath;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub(crate) const MAX_SUPERSEDES: usize = 8;

/// Records an absorbed remote hash once, keeping the newest `MAX_SUPERSEDES` so the list always reloads.
pub(crate) fn add_supersedes(list: &mut Vec<String>, hash: &str) {
    if list.iter().any(|h| h == hash) {
        return;
    }
    list.push(hash.to_string());
    if list.len() > MAX_SUPERSEDES {
        list.remove(0);
    }
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Deserializing validates: a peer's manifest is untrusted input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "EntryWire")]
pub struct Entry {
    pub hash: String,
    pub size: u64,
    pub mtime_ms: i64,
    /// Remote hashes this device's resolver already absorbed into this entry.
    #[serde(default)]
    pub supersedes: Vec<String>,
}

#[derive(Deserialize)]
struct EntryWire {
    hash: String,
    size: u64,
    mtime_ms: i64,
    #[serde(default)]
    supersedes: Vec<String>,
}

impl TryFrom<EntryWire> for Entry {
    type Error = String;
    fn try_from(w: EntryWire) -> Result<Self, String> {
        if !is_sha256_hex(&w.hash) || w.supersedes.len() > MAX_SUPERSEDES || !w.supersedes.iter().all(|h| is_sha256_hex(h)) {
            return Err("malformed manifest entry".into());
        }
        Ok(Entry { hash: w.hash, size: w.size, mtime_ms: w.mtime_ms, supersedes: w.supersedes })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub entries: BTreeMap<RelPath, Entry>,
    /// Paths that exist but cannot be synced (too large, symlink, name collision): never read as deleted.
    #[serde(default)]
    pub unsynced: BTreeSet<RelPath>,
}

impl Manifest {
    /// A missing file is an empty manifest; an unreadable or corrupt one is an error, never "empty".
    pub fn load(path: &Path) -> io::Result<Manifest> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Manifest::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        std::fs::rename(&tmp, path)
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Opens for reading without following a symlink at the last component.
pub(crate) fn open_nofollow(path: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)
}

pub(crate) fn hash_file(path: &Path) -> io::Result<String> {
    let mut f = open_nofollow(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub(crate) fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_supersedes_dedups_and_drops_oldest() {
        let hs: Vec<String> = (0..10).map(|i| format!("{i:064x}")).collect();
        let mut list = Vec::new();
        for h in &hs {
            add_supersedes(&mut list, h);
            add_supersedes(&mut list, h);
        }
        assert_eq!(list.len(), MAX_SUPERSEDES);
        assert_eq!(list.first(), Some(&hs[2]));
        assert_eq!(list.last(), Some(&hs[9]));
    }

    #[test]
    fn hash_refuses_symlink_target() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("real"), b"outside content").unwrap();
        std::os::unix::fs::symlink(d.path().join("real"), d.path().join("link")).unwrap();
        assert!(hash_file(&d.path().join("link")).is_err());
        assert!(hash_file(&d.path().join("real")).is_ok());
    }

    #[test]
    fn entry_rejects_bad_hash_and_long_supersedes() {
        let good = "a".repeat(64);
        let parse = |hash: &str, sup: &[String]| {
            let json = serde_json::json!({"hash": hash, "size": 1, "mtime_ms": 0, "supersedes": sup});
            serde_json::from_value::<Entry>(json)
        };
        assert!(parse(&good, std::slice::from_ref(&good)).is_ok());
        assert!(parse(&good, &vec![good.clone(); 8]).is_ok());
        for bad in ["", "zz", &"A".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
            assert!(parse(bad, &[]).is_err(), "{bad:?}");
            assert!(parse(&good, &[bad.to_string()]).is_err(), "supersedes {bad:?}");
        }
        assert!(parse(&good, &vec![good.clone(); 9]).is_err());
    }
}
