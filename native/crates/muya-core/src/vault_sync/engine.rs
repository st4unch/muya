//! One sync round against one peer (PRD §6.2): scan, compare with remote and base, apply, record the new base.

use super::apply::{delete_file, write_file, ApplyError};
use super::manifest::{add_supersedes, sha256_hex, Entry, Manifest};
use super::merge::{conflict_name, merge_md, MergeOutcome};
use super::path::{is_excluded, resolve_in, PathError, RelPath};
use super::plan::{plan, Action};
use super::scan::{scan, Limits, ScanError, ScanResult, SkipReason};
use super::transport::{SyncTransport, TransportError};
use super::versions::Versions;
use chrono::{DateTime, Utc};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Layout: `manifest.json`, `base-<peer>.json`, `base-<peer>/` (the `.md` files at base), `versions/`.
pub struct SyncState {
    pub dir: PathBuf,
}

impl SyncState {
    fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.json")
    }
    fn base_manifest_path(&self, peer: &str) -> PathBuf {
        self.dir.join(format!("base-{peer}.json"))
    }
    fn base_dir(&self, peer: &str) -> PathBuf {
        self.dir.join(format!("base-{peer}"))
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub taken: usize,
    pub deleted: usize,
    pub merged: usize,
    pub conflicts: Vec<RelPath>,
    pub skipped: Vec<(String, SkipReason)>,
    pub retried: usize,
    /// Paths that failed this round (the rest went on); their base is untouched.
    pub failed: Vec<(RelPath, String)>,
    /// What this round itself wrote: `Some(hash)` for a file written, `None` for one deleted.
    pub wrote: Vec<(RelPath, Option<String>)>,
}

#[derive(Debug)]
pub enum SyncError {
    Scan(ScanError),
    Transport(TransportError),
    Apply(ApplyError),
    /// The peer sent bytes that do not match the hash in its manifest.
    BadContent(RelPath),
    BadPeer,
    /// A round would delete this many of `base` known files; needs the operator's confirmation.
    MassDelete { count: usize, base: usize },
    Io(io::Error),
    /// The round wrote files and then stopped; `wrote` is what it changed (see `Report::wrote`).
    Interrupted { wrote: Vec<(RelPath, Option<String>)>, cause: Box<SyncError> },
}

impl From<ScanError> for SyncError {
    fn from(e: ScanError) -> Self {
        SyncError::Scan(e)
    }
}
impl From<TransportError> for SyncError {
    fn from(e: TransportError) -> Self {
        SyncError::Transport(e)
    }
}
impl From<ApplyError> for SyncError {
    fn from(e: ApplyError) -> Self {
        SyncError::Apply(e)
    }
}
impl From<PathError> for SyncError {
    fn from(e: PathError) -> Self {
        SyncError::Apply(ApplyError::Path(e))
    }
}
impl From<io::Error> for SyncError {
    fn from(e: io::Error) -> Self {
        SyncError::Io(e)
    }
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Scan(e) => write!(f, "scan: {e:?}"),
            SyncError::Transport(e) => e.fmt(f),
            SyncError::Apply(e) => e.fmt(f),
            SyncError::BadContent(_) => f.write_str("content does not match its hash"),
            SyncError::BadPeer => f.write_str("invalid peer id"),
            SyncError::MassDelete { count, base } => write!(f, "refusing to delete {count} of {base} files"),
            SyncError::Io(e) => e.fmt(f),
            SyncError::Interrupted { cause, .. } => cause.fmt(f),
        }
    }
}

impl std::error::Error for SyncError {}

/// This device's current manifest; a host serves it to a peer and `sync_round` starts from it.
pub fn local_manifest(root: &Path, state: &SyncState, limits: &Limits) -> Result<ScanResult, ScanError> {
    let prev = Manifest::load(&state.manifest_path())?;
    scan(root, &prev, limits)
}

fn is_md(p: &RelPath) -> bool {
    Path::new(p.as_str()).extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

struct Round<'a, T> {
    root: &'a Path,
    peer_label: &'a str,
    base_dir: PathBuf,
    manifest_path: PathBuf,
    max_file_bytes: u64,
    now: DateTime<Utc>,
    versions: Versions,
    t: &'a mut T,
    local: Manifest,
    remote: Manifest,
    base: Manifest,
    report: Report,
}

#[allow(clippy::too_many_arguments)]
pub async fn sync_round(
    root: &Path,
    state: &SyncState,
    peer: &str,
    peer_label: &str,
    is_resolver: bool,
    t: &mut impl SyncTransport,
    limits: &Limits,
    confirmed_deletes: Option<usize>,
    now: DateTime<Utc>,
) -> Result<Report, SyncError> {
    if peer.is_empty() || !peer.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(SyncError::BadPeer);
    }
    // A missing or unmounted vault must abort here: it would otherwise read as "everything was deleted".
    let scanned = local_manifest(root, state, limits)?;
    let mut remote = t.remote_manifest().await?;
    if remote.entries.len() + remote.unsynced.len() > limits.max_files {
        return Err(ScanError::TooManyFiles.into());
    }
    let mut report = Report { skipped: scanned.skipped, ..Report::default() };
    remote.unsynced.retain(|p| !is_excluded(p));
    let mut too_large = Vec::new();
    remote.entries.retain(|p, e| {
        if is_excluded(p) {
            return false;
        }
        if e.size > limits.max_file_bytes {
            too_large.push(p.clone());
            return false;
        }
        true
    });
    for p in too_large {
        report.skipped.push((p.to_string(), SkipReason::TooLarge));
        remote.unsynced.insert(p);
    }
    let base_path = state.base_manifest_path(peer);
    let base = Manifest::load(&base_path)?;
    let actions = plan(&scanned.manifest, &remote, &base, is_resolver);
    let deletes = actions.iter().filter(|a| matches!(a, Action::DeleteLocal(_))).count();
    let emptied = deletes > 0 && remote.entries.is_empty() && remote.unsynced.is_empty();
    let mass = deletes > limits.max_deletes || (deletes >= 5 && deletes * 2 > base.entries.len());
    // A confirmation covers the count the operator was shown, not whatever the peer has deleted since.
    if (mass || emptied) && confirmed_deletes.is_none_or(|n| deletes > n) {
        return Err(SyncError::MassDelete { count: deletes, base: base.entries.len() });
    }

    let mut round = Round {
        root,
        peer_label,
        base_dir: state.base_dir(peer),
        manifest_path: state.manifest_path(),
        max_file_bytes: limits.max_file_bytes,
        now,
        versions: Versions::new(state.dir.join("versions"), None),
        t,
        local: scanned.manifest,
        remote,
        base,
        report,
    };
    let outcome = round.run(actions).await;
    // Persist what was done even when the round stopped early, so absorbed conflicts are not redone.
    let saved = round.local.save(&state.manifest_path()).and_then(|_| round.base.save(&base_path));
    if let Some(cause) = outcome.err().or(saved.err().map(SyncError::from)) {
        if round.report.wrote.is_empty() {
            return Err(cause);
        }
        return Err(SyncError::Interrupted { wrote: round.report.wrote, cause: Box::new(cause) });
    }
    Ok(round.report)
}

impl<T: SyncTransport> Round<'_, T> {
    async fn run(&mut self, actions: Vec<Action>) -> Result<(), SyncError> {
        for action in actions {
            let path = action.path().clone();
            let resolving = matches!(action, Action::Resolve(_));
            let result = match action {
                Action::KeepLocal(_) => Ok(()),
                Action::CollisionSkip(p) => {
                    self.report.skipped.push((p.to_string(), SkipReason::CaseCollision));
                    Ok(())
                }
                Action::AdoptBase(p) => self.adopt(&p),
                Action::TakeRemote(p) => self.take_remote(&p).await,
                Action::DeleteLocal(p) => self.delete_local(&p),
                Action::Resolve(p) => self.resolve(&p).await,
            };
            // One bad path must not stop the others; its base entry was not touched.
            if let Err(e) = result {
                self.report.failed.push((path, e.to_string()));
            }
            // A crash after a resolve must not forget which remote version it absorbed.
            if resolving {
                self.local.save(&self.manifest_path)?;
            }
        }
        Ok(())
    }

    async fn fetch_verified(&mut self, p: &RelPath, entry: &Entry) -> Result<Vec<u8>, SyncError> {
        let bytes = self.t.fetch(p, &entry.hash).await?;
        let len = bytes.len() as u64;
        if len != entry.size || len > self.max_file_bytes || sha256_hex(&bytes) != entry.hash {
            return Err(SyncError::BadContent(p.clone()));
        }
        Ok(bytes)
    }

    async fn take_remote(&mut self, p: &RelPath) -> Result<(), SyncError> {
        let remote = self.remote.entries[p].clone();
        let bytes = self.fetch_verified(p, &remote).await?;
        match write_file(self.root, p, &bytes, self.local.entries.get(p), &self.versions, self.now) {
            Ok(entry) => {
                self.report.wrote.push((p.clone(), Some(entry.hash.clone())));
                self.local.entries.insert(p.clone(), entry);
                self.report.taken += 1;
                self.set_base(p, &remote, Some(&bytes))?;
            }
            Err(ApplyError::LocalChanged) => self.report.retried += 1,
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn delete_local(&mut self, p: &RelPath) -> Result<(), SyncError> {
        let local = self.local.entries[p].clone();
        match delete_file(self.root, p, &local, &self.versions, self.now) {
            Ok(()) => {
                self.local.entries.remove(p);
                self.drop_base(p);
                self.report.wrote.push((p.clone(), None));
                self.report.deleted += 1;
            }
            Err(ApplyError::LocalChanged) => self.report.retried += 1,
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn adopt(&mut self, p: &RelPath) -> Result<(), SyncError> {
        let (Some(local), Some(remote)) = (self.local.entries.get(p), self.remote.entries.get(p)) else {
            self.drop_base(p);
            return Ok(());
        };
        let (local, remote) = (local.clone(), remote.clone());
        if !is_md(p) {
            return self.set_base(p, &remote, None);
        }
        // The merge ancestor must be the exact bytes both sides agreed on; skip if the file moved on.
        match resolve_in(self.root, p).map(std::fs::read) {
            Ok(Ok(b)) if sha256_hex(&b) == local.hash => self.set_base(p, &remote, Some(&b)),
            // Deleted since the scan. Both sides had it, and without a base the next round would take it back from the peer.
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => self.set_base(p, &remote, None),
            _ => Ok(()),
        }
    }

    fn set_base(&mut self, p: &RelPath, agreed: &Entry, md_bytes: Option<&[u8]>) -> Result<(), SyncError> {
        if let (true, Some(bytes)) = (is_md(p), md_bytes) {
            std::fs::create_dir_all(&self.base_dir)?;
            let dest = resolve_in(&self.base_dir, p)?;
            std::fs::create_dir_all(dest.parent().expect("a resolved path has a parent"))?;
            std::fs::write(dest, bytes)?;
        }
        self.base.entries.insert(p.clone(), Entry { supersedes: Vec::new(), ..agreed.clone() });
        Ok(())
    }

    fn drop_base(&mut self, p: &RelPath) {
        self.base.entries.remove(p);
        if let Ok(copy) = resolve_in(&self.base_dir, p) {
            let _ = std::fs::remove_file(copy);
        }
    }

    async fn resolve(&mut self, p: &RelPath) -> Result<(), SyncError> {
        let local = self.local.entries[p].clone();
        let remote = self.remote.entries[p].clone();
        let remote_bytes = self.fetch_verified(p, &remote).await?;
        if let Some(text) = self.try_merge(p, &local, &remote_bytes) {
            match write_file(self.root, p, text.as_bytes(), Some(&local), &self.versions, self.now) {
                Ok(mut entry) => {
                    add_supersedes(&mut entry.supersedes, &remote.hash);
                    self.report.wrote.push((p.clone(), Some(entry.hash.clone())));
                    self.local.entries.insert(p.clone(), entry);
                    self.report.merged += 1;
                }
                Err(ApplyError::LocalChanged) => self.report.retried += 1,
                Err(e) => return Err(e.into()),
            }
            return Ok(());
        }
        let copy = conflict_name(p, self.peer_label, self.now);
        if self.local.entries.get(&copy).is_none_or(|e| e.hash != remote.hash) {
            match write_file(self.root, &copy, &remote_bytes, None, &self.versions, self.now) {
                Ok(entry) => {
                    self.report.wrote.push((copy.clone(), Some(entry.hash.clone())));
                    self.local.entries.insert(copy.clone(), entry);
                    self.report.conflicts.push(copy);
                }
                Err(ApplyError::LocalChanged) => {
                    self.report.retried += 1;
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(entry) = self.local.entries.get_mut(p) {
            add_supersedes(&mut entry.supersedes, &remote.hash);
        }
        Ok(())
    }

    /// `Some(text)` only for a clean three-way merge of three UTF-8 `.md` inputs with a verified base copy.
    fn try_merge(&self, p: &RelPath, local: &Entry, remote_bytes: &[u8]) -> Option<String> {
        if !is_md(p) {
            return None;
        }
        let base_entry = self.base.entries.get(p)?;
        let base = std::fs::read(resolve_in(&self.base_dir, p).ok()?).ok()?;
        let mine = std::fs::read(resolve_in(self.root, p).ok()?).ok()?;
        if sha256_hex(&base) != base_entry.hash || sha256_hex(&mine) != local.hash {
            return None;
        }
        let (base, mine, theirs) =
            (String::from_utf8(base).ok()?, String::from_utf8(mine).ok()?, std::str::from_utf8(remote_bytes).ok()?);
        match merge_md(&base, &mine, theirs) {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::collections::BTreeMap;
    use std::fs;

    type FetchHook = Box<dyn FnMut(&RelPath) + Send>;

    /// Serves another temp vault the way a peer host would: its own scan, its own saved manifest.
    struct MemTransport {
        root: PathBuf,
        state: SyncState,
        fetched: Vec<String>,
        before_fetch: Option<FetchHook>,
        raw_manifest: Option<String>,
        extra: Vec<(&'static str, Entry)>,
        fixed_bytes: Option<Vec<u8>>,
        limits: Limits,
    }

    impl MemTransport {
        fn new(root: &Path, state: &SyncState) -> Self {
            MemTransport {
                root: root.to_path_buf(),
                state: SyncState { dir: state.dir.clone() },
                fetched: Vec::new(),
                before_fetch: None,
                raw_manifest: None,
                extra: Vec::new(),
                fixed_bytes: None,
                limits: Limits::default(),
            }
        }
    }

    impl SyncTransport for MemTransport {
        async fn remote_manifest(&mut self) -> Result<Manifest, TransportError> {
            if let Some(json) = &self.raw_manifest {
                return serde_json::from_str(json).map_err(|e| TransportError(e.to_string()));
            }
            let mut m = local_manifest(&self.root, &self.state, &self.limits)
                .map_err(|e| TransportError(format!("{e:?}")))?
                .manifest;
            for (p, e) in &self.extra {
                m.entries.insert(RelPath::parse(p).unwrap(), e.clone());
            }
            Ok(m)
        }

        async fn fetch(&mut self, p: &RelPath, _hash: &str) -> Result<Vec<u8>, TransportError> {
            self.fetched.push(p.to_string());
            if let Some(hook) = self.before_fetch.as_mut() {
                hook(p);
            }
            if let Some(b) = &self.fixed_bytes {
                return Ok(b.clone());
            }
            std::fs::read(self.root.join(p.as_str())).map_err(|e| TransportError(e.to_string()))
        }
    }

    struct Side {
        root: PathBuf,
        state: SyncState,
        device: &'static str,
        resolver: bool,
    }

    struct World {
        dir: tempfile::TempDir,
        a: Side,
        b: Side,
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

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    fn is_zero(r: &Report) -> bool {
        r.taken == 0 && r.deleted == 0 && r.merged == 0 && r.conflicts.is_empty() && r.retried == 0
    }

    impl World {
        /// Two empty vaults; A has the smaller device id and so is the resolver.
        fn new() -> World {
            let dir = tempfile::tempdir().unwrap();
            let side = |name: &'static str, device: &'static str, resolver: bool| {
                let root = dir.path().join(name);
                fs::create_dir_all(root.join(".obsidian")).unwrap();
                Side { root, state: SyncState { dir: dir.path().join(format!("{name}-state")) }, device, resolver }
            };
            let (a, b) = (side("a", "aaa", true), side("b", "bbb", false));
            World { dir, a, b }
        }

        fn put(side: &Side, rel: &str, bytes: &[u8]) {
            let p = side.root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, bytes).unwrap();
        }

        async fn round(me: &Side, other_label: &str, t: &mut MemTransport, confirmed: Option<usize>) -> Result<Report, SyncError> {
            sync_round(&me.root, &me.state, "peer1", other_label, me.resolver, t, &Limits::default(), confirmed, now()).await
        }

        async fn round_a(&self) -> Result<Report, SyncError> {
            Self::round(&self.a, self.b.device, &mut MemTransport::new(&self.b.root, &self.b.state), None).await
        }

        async fn round_b(&self) -> Result<Report, SyncError> {
            Self::round(&self.b, self.a.device, &mut MemTransport::new(&self.a.root, &self.a.state), None).await
        }

        async fn round_b_confirmed(&self) -> Result<Report, SyncError> {
            Self::round(&self.b, self.a.device, &mut MemTransport::new(&self.a.root, &self.a.state), Some(usize::MAX)).await
        }

        async fn quiet(&self) {
            for _ in 0..8 {
                let ra = self.round_a().await.unwrap();
                let rb = self.round_b().await.unwrap();
                if is_zero(&ra) && is_zero(&rb) {
                    return;
                }
            }
            panic!("did not converge");
        }
    }

    fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, Vec<u8>>) {
            for e in fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if e.file_type().unwrap().is_dir() {
                    walk(&e.path(), &format!("{rel}{name}/"), out);
                } else {
                    out.insert(format!("{rel}{name}"), fs::read(e.path()).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, "", &mut out);
        out
    }

    fn versions_hold(state: &SyncState, bytes: &[u8]) -> bool {
        let dir = state.dir.join("versions");
        if !dir.exists() {
            return false;
        }
        fn walk(d: &Path, bytes: &[u8]) -> bool {
            fs::read_dir(d).unwrap().any(|e| {
                let p = e.unwrap().path();
                if p.is_dir() { walk(&p, bytes) } else { fs::read(&p).unwrap() == bytes }
            })
        }
        walk(&dir, bytes)
    }

    fn conflict_copies(root: &Path) -> Vec<String> {
        files(root).into_keys().filter(|k| k.contains("(conflict ")).collect()
    }

    #[tokio::test]
    async fn create_edit_delete_propagate() {
        let w = World::new();
        World::put(&w.a, "n/one.md", b"v1\n");
        World::put(&w.a, "pic.png", &[1, 2, 3]);
        w.quiet().await;
        assert_eq!(files(&w.a.root), files(&w.b.root));
        assert_eq!(files(&w.b.root).len(), 2);

        World::put(&w.a, "n/one.md", b"v2 longer\n");
        w.quiet().await;
        assert_eq!(fs::read(w.b.root.join("n/one.md")).unwrap(), b"v2 longer\n");

        fs::remove_file(w.a.root.join("n/one.md")).unwrap();
        w.quiet().await;
        assert!(!w.b.root.join("n/one.md").exists());
        assert_eq!(files(&w.a.root), files(&w.b.root));
    }

    #[tokio::test]
    async fn rename_propagates_as_delete_plus_create_and_old_is_stashed() {
        let w = World::new();
        World::put(&w.a, "x.md", b"content of x\n");
        w.quiet().await;
        fs::rename(w.a.root.join("x.md"), w.a.root.join("y.md")).unwrap();
        w.quiet().await;
        assert!(!w.b.root.join("x.md").exists());
        assert_eq!(fs::read(w.b.root.join("y.md")).unwrap(), b"content of x\n");
        assert!(versions_hold(&w.b.state, b"content of x\n"));
    }

    #[tokio::test]
    async fn offline_non_overlapping_md_edits_merge() {
        let w = World::new();
        World::put(&w.a, "n.md", lines(12).as_bytes());
        w.quiet().await;
        World::put(&w.a, "n.md", lines(12).replace("line 2\n", "edit on A\n").as_bytes());
        World::put(&w.b, "n.md", lines(12).replace("line 11\n", "edit on B\n").as_bytes());
        w.quiet().await;
        let (fa, fb) = (files(&w.a.root), files(&w.b.root));
        assert_eq!(fa, fb);
        let text = String::from_utf8(fa["n.md"].clone()).unwrap();
        assert!(text.contains("edit on A") && text.contains("edit on B"));
        assert_eq!(fa.len(), 1, "no conflict copy: {:?}", fa.keys());
    }

    #[tokio::test]
    async fn overlapping_md_edits_keep_both() {
        let w = World::new();
        World::put(&w.a, "n.md", lines(5).as_bytes());
        w.quiet().await;
        World::put(&w.a, "n.md", lines(5).replace("line 3\n", "A says\n").as_bytes());
        World::put(&w.b, "n.md", lines(5).replace("line 3\n", "B says\n").as_bytes());
        w.quiet().await;
        let (fa, fb) = (files(&w.a.root), files(&w.b.root));
        assert_eq!(fa, fb);
        assert_eq!(conflict_copies(&w.a.root).len(), 1, "{:?}", fa.keys());
        assert!(conflict_copies(&w.a.root)[0].contains("(conflict bbb "), "named after the peer the bytes came from");
        assert!(fa.values().all(|v| !String::from_utf8_lossy(v).contains("<<<<<<<")));
        let all: Vec<String> = fa.values().map(|v| String::from_utf8_lossy(v).to_string()).collect();
        assert!(all.iter().any(|t| t.contains("A says")) && all.iter().any(|t| t.contains("B says")));
    }

    #[tokio::test]
    async fn binary_conflict_keeps_both() {
        let w = World::new();
        World::put(&w.a, "i.png", &[0, 1]);
        w.quiet().await;
        World::put(&w.a, "i.png", &[0, 2]);
        World::put(&w.b, "i.png", &[0, 3]);
        w.quiet().await;
        assert_eq!(files(&w.a.root), files(&w.b.root));
        let fa = files(&w.a.root);
        assert_eq!(conflict_copies(&w.a.root).len(), 1);
        assert_eq!(fa["i.png"], [0, 2]);
        assert!(fa.values().any(|v| v == &[0, 3]));
    }

    #[tokio::test]
    async fn delete_vs_edit_keeps_file_on_both() {
        let w = World::new();
        World::put(&w.a, "f.md", b"original\n");
        World::put(&w.a, "other.md", b"stays\n");
        w.quiet().await;
        fs::remove_file(w.a.root.join("f.md")).unwrap();
        World::put(&w.b, "f.md", b"edited on B\n");
        w.quiet().await;
        assert_eq!(fs::read(w.a.root.join("f.md")).unwrap(), b"edited on B\n");
        assert_eq!(files(&w.a.root), files(&w.b.root));
    }

    #[tokio::test]
    async fn every_replaced_or_deleted_file_is_in_versions() {
        let w = World::new();
        World::put(&w.a, "e.md", b"edited-old\n");
        World::put(&w.a, "d.md", b"deleted-old\n");
        w.quiet().await;
        World::put(&w.a, "e.md", b"edited-new\n");
        fs::remove_file(w.a.root.join("d.md")).unwrap();
        w.quiet().await;
        assert!(versions_hold(&w.b.state, b"edited-old\n"));
        assert!(versions_hold(&w.b.state, b"deleted-old\n"));
    }

    #[tokio::test]
    async fn excluded_and_symlinks_never_fetched() {
        let w = World::new();
        World::put(&w.a, "ok.md", b"ok\n");
        World::put(&w.a, ".obsidian/app.json", b"{}");
        World::put(&w.a, ".trash/t.md", b"t");
        World::put(&w.a, "d/.DS_Store", b"x");
        let outside = w.dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("s.md"), b"secret").unwrap();
        std::os::unix::fs::symlink(outside.join("s.md"), w.a.root.join("link.md")).unwrap();
        std::os::unix::fs::symlink(&outside, w.a.root.join("linkdir")).unwrap();

        // A hostile peer may also list excluded paths in its manifest; they must be ignored.
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        t.extra = vec![
            (".obsidian/evil.json", entry_of(b"e")),
            (".git/hooks/pre-commit", entry_of(b"e")),
            ("d/.DS_Store", entry_of(b"e")),
        ];
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!(t.fetched, ["ok.md"]);
        assert_eq!(r.taken, 1);
        assert_eq!(files(&w.b.root).keys().collect::<Vec<_>>(), ["ok.md"]);
        assert!(!w.b.root.join(".obsidian/evil.json").exists() && !w.b.root.join(".git").exists());
    }

    #[tokio::test]
    async fn first_sync_of_two_full_vaults_deletes_nothing() {
        let w = World::new();
        World::put(&w.a, "only_a.md", b"only a\n");
        World::put(&w.a, "shared.md", b"A-version\n");
        World::put(&w.b, "only_b.md", b"only b\n");
        World::put(&w.b, "shared.md", b"B-version\n");
        w.quiet().await;
        let (fa, fb) = (files(&w.a.root), files(&w.b.root));
        assert_eq!(fa, fb);
        for name in ["only_a.md", "only_b.md", "shared.md"] {
            assert!(fa.contains_key(name), "{name}");
        }
        assert_eq!(conflict_copies(&w.a.root).len(), 1);
        for v in [&b"A-version\n"[..], b"B-version\n"] {
            assert!(fa.values().any(|x| x == v));
        }
    }

    #[tokio::test]
    async fn hostile_manifest_paths_rejected() {
        let w = World::new();
        let outside = w.dir.path().join("x1");
        let abs = w.dir.path().join("x2");
        let nested = w.dir.path().join("x3");
        let hash = sha256_hex(b"evil");
        let item = |k: &str| format!("\"{k}\":{{\"hash\":\"{hash}\",\"size\":4,\"mtime_ms\":0}}");
        let json = format!(
            "{{\"entries\":{{{},{},{}}}}}",
            item("../x1"),
            item(abs.to_str().unwrap()),
            item("a/../../x3")
        );
        for raw in [json.clone(), format!("{{\"entries\":{{{}}}}}", item("../x1"))] {
            let mut t = MemTransport::new(&w.a.root, &w.a.state);
            t.raw_manifest = Some(raw);
            t.fixed_bytes = Some(b"evil".to_vec());
            let r = World::round(&w.b, w.a.device, &mut t, None).await;
            assert!(matches!(r, Err(SyncError::Transport(_))), "the manifest is rejected as a whole: {r:?}");
            assert!(t.fetched.is_empty(), "nothing is fetched for a hostile manifest");
        }
        for p in [&outside, &abs, &nested] {
            assert!(!p.exists(), "{p:?} was written outside the vault");
        }
        assert!(files(&w.b.root).is_empty());
    }

    #[tokio::test]
    async fn bad_content_hash_writes_nothing() {
        let w = World::new();
        World::put(&w.a, "a.md", b"real\n");
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        t.fixed_bytes = Some(b"tampered\n".to_vec());
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!(r.taken, 0);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].0, rp("a.md"));
        assert!(files(&w.b.root).is_empty());
        assert!(fs::read_dir(&w.b.root).unwrap().all(|e| e.unwrap().file_name() == ".obsidian"));
        assert!(Manifest::load(&w.b.state.dir.join("base-peer1.json")).unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn local_edit_during_round_survives() {
        let w = World::new();
        World::put(&w.a, "n.md", lines(12).as_bytes());
        w.quiet().await;
        World::put(&w.a, "n.md", lines(12).replace("line 2\n", "edit on A\n").as_bytes());

        let b_file = w.b.root.join("n.md");
        let edited = lines(12).replace("line 11\n", "obsidian saved this mid-sync\n");
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        let content = edited.clone();
        t.before_fetch = Some(Box::new(move |_| fs::write(&b_file, &content).unwrap()));
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!((r.taken, r.retried), (0, 1));
        assert_eq!(fs::read_to_string(w.b.root.join("n.md")).unwrap(), edited);

        w.quiet().await;
        let (fa, fb) = (files(&w.a.root), files(&w.b.root));
        assert_eq!(fa, fb);
        let text = String::from_utf8(fa["n.md"].clone()).unwrap();
        assert!(text.contains("edit on A") && text.contains("obsidian saved this mid-sync"));
    }

    #[tokio::test]
    async fn missing_vault_root_aborts_and_peer_keeps_files() {
        let w = World::new();
        World::put(&w.a, "keep.md", b"precious\n");
        w.quiet().await;
        fs::remove_dir_all(&w.a.root).unwrap();
        assert!(matches!(w.round_a().await, Err(SyncError::Scan(ScanError::RootMissing))));
        assert!(w.round_b().await.is_err(), "the peer cannot read the missing vault, so it deletes nothing");
        assert_eq!(fs::read(w.b.root.join("keep.md")).unwrap(), b"precious\n");

        fs::create_dir_all(&w.a.root).unwrap();
        assert!(matches!(w.round_a().await, Err(SyncError::Scan(ScanError::RootNotVault))));
        assert!(w.round_b().await.is_err());
        assert_eq!(fs::read(w.b.root.join("keep.md")).unwrap(), b"precious\n");
    }

    #[tokio::test]
    async fn emptied_peer_vault_aborts_and_deletes_nothing() {
        let w = World::new();
        World::put(&w.a, "one.md", b"1\n");
        World::put(&w.a, "two.md", b"2\n");
        w.quiet().await;
        fs::remove_file(w.a.root.join("one.md")).unwrap();
        fs::remove_file(w.a.root.join("two.md")).unwrap();
        assert!(w.round_a().await.is_ok(), "an empty local side only ever pulls");
        assert!(matches!(w.round_b().await, Err(SyncError::MassDelete { count: 2, base: 2 })));
        assert_eq!(files(&w.b.root).len(), 2);
    }

    #[tokio::test]
    async fn remote_oversize_file_is_not_deleted_locally() {
        let w = World::new();
        World::put(&w.a, "big.bin", &[7u8; 50]);
        World::put(&w.a, "keep.md", b"k\n");
        w.quiet().await;
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        t.limits.max_file_bytes = 10;
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!(r.deleted, 0);
        assert_eq!(fs::read(w.b.root.join("big.bin")).unwrap(), [7u8; 50]);
    }

    #[tokio::test]
    async fn remote_symlinked_file_is_not_deleted_locally() {
        let w = World::new();
        World::put(&w.a, "real.md", b"r\n");
        World::put(&w.a, "keep.md", b"k\n");
        w.quiet().await;
        let outside = w.dir.path().join("elsewhere.md");
        fs::write(&outside, b"x").unwrap();
        fs::remove_file(w.a.root.join("real.md")).unwrap();
        std::os::unix::fs::symlink(&outside, w.a.root.join("real.md")).unwrap();
        let r = w.round_b().await.unwrap();
        assert_eq!(r.deleted, 0);
        assert_eq!(fs::read(w.b.root.join("real.md")).unwrap(), b"r\n");
    }

    async fn ten_files_world() -> World {
        let w = World::new();
        for i in 0..10 {
            World::put(&w.a, &format!("n{i}.md"), format!("note {i}\n").as_bytes());
        }
        w.quiet().await;
        w
    }

    #[tokio::test]
    async fn mass_delete_is_refused() {
        let w = ten_files_world().await;
        for i in 0..9 {
            fs::remove_file(w.a.root.join(format!("n{i}.md"))).unwrap();
        }
        assert!(matches!(w.round_b().await, Err(SyncError::MassDelete { count: 9, base: 10 })));
        assert_eq!(files(&w.b.root).len(), 10);
    }

    #[tokio::test]
    async fn mass_delete_allowed_when_confirmed() {
        let w = ten_files_world().await;
        for i in 0..9 {
            fs::remove_file(w.a.root.join(format!("n{i}.md"))).unwrap();
        }
        let r = w.round_b_confirmed().await.unwrap();
        assert_eq!(r.deleted, 9);
        assert_eq!(files(&w.b.root).len(), 1);
    }

    #[tokio::test]
    async fn a_confirmed_count_does_not_cover_more_deletes() {
        let w = ten_files_world().await;
        for i in 0..9 {
            fs::remove_file(w.a.root.join(format!("n{i}.md"))).unwrap();
        }
        let b = World::round(&w.b, w.a.device, &mut MemTransport::new(&w.a.root, &w.a.state), Some(5)).await;
        assert!(matches!(b, Err(SyncError::MassDelete { count: 9, base: 10 })), "{b:?}");
        assert_eq!(files(&w.b.root).len(), 10, "nothing was deleted");
        let r = World::round(&w.b, w.a.device, &mut MemTransport::new(&w.a.root, &w.a.state), Some(9)).await.unwrap();
        assert_eq!(r.deleted, 9);
    }

    #[test]
    fn a_bad_content_error_names_no_file() {
        let e = SyncError::BadContent(rp("secret-title.md"));
        assert!(!e.to_string().contains("secret"), "{e}");
    }

    #[tokio::test]
    async fn a_note_deleted_while_a_round_adopts_it_stays_deleted() {
        let w = World::new();
        World::put(&w.a, "n.md", b"n\n");
        World::put(&w.a, "edited.md", b"one\n");
        w.round_b().await.unwrap();
        // A has no base yet; its first round fetches `a.md` and then adopts the other two.
        World::put(&w.b, "a.md", b"a\n");
        let mut t = MemTransport::new(&w.b.root, &w.b.state);
        let root = w.a.root.clone();
        t.before_fetch = Some(Box::new(move |_| {
            fs::remove_file(root.join("n.md")).unwrap();
            fs::write(root.join("edited.md"), "two\n").unwrap();
        }));
        World::round(&w.a, w.b.device, &mut t, None).await.unwrap();
        w.quiet().await;
        assert!(!w.a.root.join("n.md").exists() && !w.b.root.join("n.md").exists());
        assert!(versions_hold(&w.b.state, b"n\n"), "the peer keeps the deleted note in its history");
        let kept = files(&w.a.root);
        assert!(kept == files(&w.b.root) && kept.values().any(|b| b == b"two\n"), "an edit made meanwhile is not lost: {kept:?}");
    }

    #[tokio::test]
    async fn the_report_lists_what_the_round_wrote() {
        let w = World::new();
        World::put(&w.a, "x.md", b"x\n");
        World::put(&w.a, "y.md", b"y\n");
        w.quiet().await;
        fs::remove_file(w.a.root.join("y.md")).unwrap();
        World::put(&w.a, "z.md", b"z\n");
        let r = w.round_b().await.unwrap();
        let mut wrote = r.wrote.clone();
        wrote.sort();
        assert_eq!(wrote, vec![(rp("y.md"), None), (rp("z.md"), Some(sha256_hex(b"z\n")))]);
    }

    #[tokio::test]
    async fn a_save_failure_still_reports_what_was_written() {
        use std::os::unix::fs::PermissionsExt;
        let w = World::new();
        World::put(&w.a, "pic.png", b"png bytes");
        let state_dir = w.b.state.dir.clone();
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        // The manifest cannot be saved once the file is written.
        t.before_fetch = Some(Box::new(move |_| {
            fs::create_dir_all(&state_dir).unwrap();
            fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o555)).unwrap();
        }));
        let out = World::round(&w.b, w.a.device, &mut t, None).await;
        fs::set_permissions(&w.b.state.dir, fs::Permissions::from_mode(0o755)).unwrap();
        match out {
            Err(SyncError::Interrupted { wrote, .. }) => assert_eq!(wrote, vec![(rp("pic.png"), Some(sha256_hex(b"png bytes")))]),
            other => panic!("{other:?}"),
        }
        assert!(w.b.root.join("pic.png").exists());
    }

    #[tokio::test]
    async fn small_delete_passes() {
        let w = ten_files_world().await;
        fs::remove_file(w.a.root.join("n0.md")).unwrap();
        fs::remove_file(w.a.root.join("n1.md")).unwrap();
        assert_eq!(w.round_b().await.unwrap().deleted, 2);
    }

    #[tokio::test]
    async fn one_bad_path_does_not_block_others() {
        let w = World::new();
        World::put(&w.a, "foo/x.md", b"x\n");
        World::put(&w.a, "zzz.md", b"z\n");
        World::put(&w.b, "foo", b"a plain file where the peer has a folder");
        let r = w.round_b().await.unwrap();
        assert_eq!(r.taken, 1);
        assert_eq!(fs::read(w.b.root.join("zzz.md")).unwrap(), b"z\n");
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].0, rp("foo/x.md"));
        assert!(!Manifest::load(&w.b.state.dir.join("base-peer1.json")).unwrap().entries.contains_key(&rp("foo/x.md")));
    }

    #[tokio::test]
    async fn oversized_fetch_rejected() {
        let w = World::new();
        let big = vec![b'a'; 100];
        let lying = Entry { size: 4, ..entry_of(&big) };
        let json = serde_json::json!({"entries": {"a.md": lying}}).to_string();
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        t.raw_manifest = Some(json);
        t.fixed_bytes = Some(big);
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!(r.taken, 0);
        assert_eq!(r.failed.len(), 1, "a payload bigger than the manifest size is refused even if its hash matches");
        assert!(files(&w.b.root).is_empty());
    }

    #[tokio::test]
    async fn remote_dotfile_is_never_fetched() {
        let w = World::new();
        World::put(&w.a, "ok.md", b"ok\n");
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        t.extra = vec![(".envrc", entry_of(b"e")), ("notes/.gitattributes", entry_of(b"e"))];
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!(t.fetched, ["ok.md"]);
        assert!(r.failed.is_empty());
        assert_eq!(files(&w.b.root).keys().collect::<Vec<_>>(), ["ok.md"]);
        assert!(!w.b.root.join(".envrc").exists() && !w.b.root.join("notes").exists());
    }

    #[tokio::test]
    async fn dotfile_only_vault_changes_nothing_on_peer() {
        let w = World::new();
        World::put(&w.a, ".envrc", b"secret\n");
        World::put(&w.a, "notes/.hidden.md", b"h\n");
        let r = w.round_b().await.unwrap();
        assert_eq!((r.taken, r.deleted, r.failed.len()), (0, 0, 0));
        assert!(fs::read_dir(&w.b.root).unwrap().all(|e| e.unwrap().file_name() == ".obsidian"));
        w.quiet().await;
        assert!(!w.b.root.join(".envrc").exists());
    }

    #[tokio::test]
    async fn supersedes_is_capped_and_manifest_reloads() {
        let w = World::new();
        World::put(&w.a, "a.md", b"A\n");
        let mut newest = String::new();
        for i in 1..=10usize {
            let bytes = format!("B{}\n", "x".repeat(i));
            World::put(&w.b, "a.md", bytes.as_bytes());
            newest = sha256_hex(bytes.as_bytes());
            let mut t = MemTransport::new(&w.b.root, &w.b.state);
            let at = now() + chrono::Duration::minutes(i as i64);
            sync_round(&w.a.root, &w.a.state, "peer1", "bbb", true, &mut t, &Limits::default(), None, at).await.unwrap();
        }
        let path = w.a.state.dir.join("manifest.json");
        let loaded = Manifest::load(&path).expect("the engine must be able to reload its own manifest");
        let sup = &loaded.entries[&rp("a.md")].supersedes;
        assert!(sup.len() <= 8, "{}", sup.len());
        assert!(sup.contains(&newest));
        loaded.save(&path).unwrap();
        Manifest::load(&path).unwrap();
    }

    #[tokio::test]
    async fn remote_temp_name_is_ignored() {
        let w = World::new();
        World::put(&w.a, "ok.md", b"ok\n");
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        t.extra = vec![(".muya-sync-deadbeef.tmp", entry_of(b"e")), ("d/.muya-sync-deadbeef.tmp", entry_of(b"e"))];
        let r = World::round(&w.b, w.a.device, &mut t, None).await.unwrap();
        assert_eq!(t.fetched, ["ok.md"]);
        assert!(r.failed.is_empty() && r.retried == 0);
    }

    #[tokio::test]
    async fn resolve_persists_supersedes_immediately() {
        let w = World::new();
        World::put(&w.a, "a.md", b"A\n");
        World::put(&w.b, "a.md", b"B\n");
        World::put(&w.b, "z.md", b"z\n");
        let (root, state) = (w.a.root.clone(), SyncState { dir: w.a.state.dir.clone() });
        let mut t = MemTransport::new(&w.b.root, &w.b.state);
        // Stands in for the process dying after the Resolve action.
        t.before_fetch = Some(Box::new(|p| assert_ne!(p.as_str(), "z.md", "simulated crash")));
        let handle = tokio::spawn(async move {
            sync_round(&root, &state, "peer1", "bbb", true, &mut t, &Limits::default(), None, now()).await
        });
        assert!(handle.await.unwrap_err().is_panic());
        let saved = Manifest::load(&w.a.state.dir.join("manifest.json")).unwrap();
        assert!(!saved.entries[&rp("a.md")].supersedes.is_empty(), "supersedes must be on disk before the next action runs");
    }

    #[tokio::test]
    async fn converges() {
        let w = World::new();
        World::put(&w.a, "a.md", lines(12).as_bytes());
        World::put(&w.a, "b.png", &[1]);
        World::put(&w.b, "c.md", b"c\n");
        w.quiet().await;
        World::put(&w.a, "a.md", lines(12).replace("line 4\n", "A\n").as_bytes());
        World::put(&w.b, "a.md", lines(12).replace("line 4\n", "B\n").as_bytes());
        w.quiet().await;
        for _ in 0..2 {
            for r in [w.round_a().await.unwrap(), w.round_b().await.unwrap()] {
                assert!(is_zero(&r) && r.skipped.is_empty(), "{r:?}");
            }
        }
    }

    #[tokio::test]
    async fn bad_peer_id_is_refused() {
        let w = World::new();
        let mut t = MemTransport::new(&w.a.root, &w.a.state);
        let r = sync_round(&w.b.root, &w.b.state, "../x", "aaa", false, &mut t, &Limits::default(), None, now()).await;
        assert!(matches!(r, Err(SyncError::BadPeer)));
    }
}
