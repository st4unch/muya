//! Vault-relative path keys and the checks that keep a peer's paths inside the vault (PRD §6.1, §6.8).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathError {
    Invalid,
    Symlink,
    Outside,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PathError::Invalid => "invalid vault path",
            PathError::Symlink => "path goes through a symlink",
            PathError::Outside => "path leaves the vault",
        })
    }
}

impl std::error::Error for PathError {}

/// Relative, `/`-separated, NFC. Deserializing validates, so a hostile manifest cannot hold a bad key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct RelPath(String);

impl TryFrom<String> for RelPath {
    type Error = PathError;
    fn try_from(s: String) -> Result<Self, PathError> {
        RelPath::parse(&s)
    }
}

impl RelPath {
    pub fn parse(s: &str) -> Result<RelPath, PathError> {
        let nfc: String = s.nfc().collect();
        if nfc.is_empty() || nfc.starts_with('/') || nfc.contains('\\') || nfc.contains('\0') {
            return Err(PathError::Invalid);
        }
        if nfc.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
            return Err(PathError::Invalid);
        }
        Ok(RelPath(nfc))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Two paths with the same key cannot coexist on a case-insensitive volume.
    pub fn fold_key(&self) -> String {
        self.0.to_lowercase().nfc().collect()
    }
}

impl fmt::Display for RelPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Name of a half-written file left by apply; never synced.
pub(crate) fn is_temp_name(name: &str) -> bool {
    name.starts_with(".muya-sync-") && name.ends_with(".tmp")
}

/// Dot-folders anywhere in the path, `.DS_Store` and apply temp files are never synced.
pub fn is_excluded(p: &RelPath) -> bool {
    let mut parts = p.0.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            if part.starts_with('.') {
                return true;
            }
        } else if part == ".DS_Store" || is_temp_name(part) {
            return true;
        }
    }
    false
}

/// Absolute path of `p` under `root`; refuses a symlinked root, a symlinked existing component, or a path that leaves `root`.
pub fn resolve_in(root: &Path, p: &RelPath) -> Result<PathBuf, PathError> {
    if std::fs::symlink_metadata(root).map_err(|_| PathError::Outside)?.file_type().is_symlink() {
        return Err(PathError::Symlink);
    }
    let mut out = root.to_path_buf();
    let mut checking = true;
    for comp in Path::new(&p.0).components() {
        let Component::Normal(name) = comp else {
            return Err(PathError::Outside);
        };
        out.push(name);
        if checking {
            match std::fs::symlink_metadata(&out) {
                Ok(m) if m.file_type().is_symlink() => return Err(PathError::Symlink),
                Ok(_) => {}
                Err(_) => checking = false,
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rp(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    #[test]
    fn parse_rejects() {
        for bad in ["", "/a", "a/../b", "..", "a//b", "a\\b", "a\0b", "./a"] {
            assert!(RelPath::parse(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn parse_normalizes_nfc() {
        assert_eq!(rp("e\u{301}.md"), rp("\u{e9}.md"));
    }

    #[test]
    fn fold_key_case() {
        assert_eq!(rp("Note.md").fold_key(), rp("note.md").fold_key());
        assert_ne!(rp("Note.md"), rp("note.md"));
    }

    #[test]
    fn excluded() {
        for p in [".obsidian/app.json", ".smart-env/x.ajson", ".trash/a.md", ".git/HEAD", "a/.DS_Store", ".hidden/x.md", ".muya-sync-ab12.tmp", "d/.muya-sync-ab12.tmp"] {
            assert!(is_excluded(&rp(p)), "{p}");
        }
        for p in ["notes/a.md", "assets/img.png", "a.b/c.md"] {
            assert!(!is_excluded(&rp(p)), "{p}");
        }
    }

    #[test]
    fn resolve_refuses_symlinked_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
        assert_eq!(resolve_in(&root, &rp("link/a.md")), Err(PathError::Symlink));
        assert_eq!(resolve_in(&root, &rp("plain/a.md")), Ok(root.join("plain/a.md")));
    }

    #[test]
    fn resolve_refuses_symlinked_root() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.path().join("vault");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(resolve_in(&link, &rp("a.md")), Err(PathError::Symlink));
    }
}
