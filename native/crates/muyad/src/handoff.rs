//! P1.5 (PRD update-keeps-sessions D15, D19): which ptyd image runs, whether it is `muyad`'s sibling, and the attempt
//! latch in `handoff-attempts.json` that makes one image pair get at most one `Handoff` (and one idle replacement).

use muya_peer::Cdhash;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const ATTEMPTS_FILE: &str = "handoff-attempts.json";
pub const LATCH_SCHEMA: u16 = 1;
/// §2.1: re-linked to the sibling under the pre-handoff pid within this, or the attempt failed.
pub const RELINK_WINDOW: Duration = Duration::from_secs(15);
/// ptyd answers `Handoff` after probe (2 s) + quiesce (2 s) + verify (5 s); the rest is margin for a loaded host.
pub const HANDOFF_REPLY_WINDOW: Duration = Duration::from_secs(20);
/// §2.1 idle replacement: the spawn gate opens after the ack and the re-link, or after this.
pub const IDLE_GATE_WINDOW: Duration = Duration::from_secs(10);
/// §2.1 input in flight: beyond this per session the frame is answered `Busy`, never cut.
pub const HELD_INPUT_MAX: usize = 1 << 20;
/// The file stays small for ten years of updates: only the newest records matter to the latch.
const MAX_RECORDS: usize = 64;
/// `ProbeFailed` / `Busy` arrive before `HandoffStarting` (nothing was exec'd), so they may be retried (§2.1), but
/// only this many times per pair, spaced by [`TRANSIENT_RETRY_AFTER`], so the bound still survives restarts (D19).
pub const TRANSIENT_TRIES: u32 = 3;
pub const TRANSIENT_RETRY_AFTER: Duration = Duration::from_secs(30);
/// D19: this many ptyd deaths inside [`DEATH_WINDOW`] suspend automatic restore.
pub const DEATHS_TO_SUSPEND: usize = 3;
pub const DEATH_WINDOW: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

pub fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| FileId { dev: m.dev(), ino: m.ino() })
}

/// The kernel's current name of a process's executable; `None` when it is gone (deleted) or unreadable.
pub fn pid_path(pid: i32) -> Option<PathBuf> {
    let mut buf = vec![0u8; 4 * libc::MAXPATHLEN as usize];
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&buf[..n as usize])))
}

/// What muyad knows about the ptyd on its link, read once per link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtydFacts {
    pub pid: i32,
    pub path: Option<PathBuf>,
    pub image: Option<FileId>,
    /// Read through the audit token, so a reused pid cannot answer.
    pub cdhash: Option<Cdhash>,
    pub minor: u16,
    pub build: String,
}

impl PtydFacts {
    pub fn read(stream: &std::os::unix::net::UnixStream) -> Option<(i32, Option<Cdhash>)> {
        let token = muya_peer::peer_audit_token(stream).ok()?;
        let pid = u32::from_ne_bytes(token[20..24].try_into().unwrap()) as i32;
        Some((pid, muya_peer::kernel_identity(&token).cdhash))
    }
}

/// The sibling, identified by file and (when readable) by cdhash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sibling {
    pub path: PathBuf,
    pub image: FileId,
    pub cdhash: Option<Cdhash>,
}

impl Sibling {
    pub fn read(path: &Path) -> Option<Self> {
        Some(Self { path: path.to_owned(), image: file_id(path)?, cdhash: crate::handoff_policy::pin_cdhash(path) })
    }

    /// D15: same file, and no cdhash disagreement. An unreadable identity counts as "not the sibling".
    pub fn runs_in(&self, f: &PtydFacts) -> bool {
        f.image == Some(self.image) && !matches!((f.cdhash, self.cdhash), (Some(a), Some(b)) if a != b)
    }

    /// The latch key: the running image (file + kernel cdhash) and the sibling's pinned cdhash (D19).
    pub fn pair(&self, f: &PtydFacts) -> String {
        let image = f.image.map_or("-".to_owned(), |i| format!("{}:{}", i.dev, i.ino));
        let hex = |h: Option<Cdhash>| h.map_or("-".to_owned(), |h| muya_proto::hex(&h));
        format!("{image}|{}|{}:{}|{}", hex(f.cdhash), self.image.dev, self.image.ino, hex(self.cdhash))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    pub pair: String,
    /// `handoff` or `idle`.
    pub kind: String,
    /// `started`, `ok`, `refused` (transient, retry pending) or `failed`.
    pub state: String,
    pub pid: i32,
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Transient refusals of this pair so far.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tries: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Record {
    pub fn retry_due(&self) -> bool {
        self.state == "refused" && now_ms().saturating_sub(self.at_ms) >= TRANSIENT_RETRY_AFTER.as_millis() as u64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LatchFile {
    pub schema: u16,
    #[serde(default)]
    pub attempts: Vec<Record>,
    /// D19: ptyd death times (ms), pruned to [`DEATH_WINDOW`].
    #[serde(default)]
    pub deaths: Vec<u64>,
}

pub struct Latch {
    pub path: PathBuf,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Latch {
    pub fn in_dir(dir: &Path) -> Self {
        Self { path: dir.join(ATTEMPTS_FILE) }
    }

    /// A file of a higher schema or one that does not parse is never overwritten; the caller then hands nothing off.
    pub fn load(&self) -> Result<LatchFile, String> {
        match std::fs::read(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LatchFile { schema: LATCH_SCHEMA, ..Default::default() }),
            Err(e) => Err(format!("{}: {e}", self.path.display())),
            Ok(bytes) => {
                let f: LatchFile = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", self.path.display()))?;
                if f.schema != LATCH_SCHEMA {
                    return Err(format!("{}: schema {} is not {LATCH_SCHEMA}", self.path.display(), f.schema));
                }
                Ok(f)
            }
        }
    }

    fn save(&self, f: &LatchFile) -> io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = self.path.with_extension("json.tmp");
        {
            let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            out.write_all(serde_json::to_string(f).map_err(io::Error::other)?.as_bytes())?;
            out.sync_all()?;
        }
        std::fs::rename(&tmp, &self.path)?;
        if let Some(dir) = self.path.parent().and_then(|d| std::fs::File::open(d).ok()) {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    pub fn state(&self, pair: &str, kind: &str) -> Result<Option<Record>, String> {
        Ok(self.load()?.attempts.into_iter().rev().find(|r| r.pair == pair && r.kind == kind))
    }

    /// Durable before it returns: `started` must be on disk before the `Handoff` frame leaves (D19).
    pub fn record(&self, pair: &str, kind: &str, state: &str, pid: i32, detail: &str) -> io::Result<()> {
        let mut f = self.load().map_err(io::Error::other)?;
        // The transient-refusal count must outlive the `started` record of a retry, or the bound resets each time.
        let tries = f.attempts.iter().rev().find(|r| r.pair == pair && r.kind == kind).map_or(0, |r| r.tries);
        f.attempts.retain(|r| !(r.pair == pair && r.kind == kind));
        f.attempts.push(Record { pair: pair.into(), kind: kind.into(), state: state.into(), pid, at_ms: now_ms(), detail: detail.into(), tries });
        let excess = f.attempts.len().saturating_sub(MAX_RECORDS);
        f.attempts.drain(..excess);
        self.save(&f)
    }

    /// Records a transient handoff refusal; `Ok(true)` once the pair has used its [`TRANSIENT_TRIES`] (now `failed`).
    pub fn refuse(&self, pair: &str, pid: i32, detail: &str) -> io::Result<bool> {
        let mut f = self.load().map_err(io::Error::other)?;
        let prior = f.attempts.iter().rev().find(|r| r.pair == pair && r.kind == "handoff").map_or(0, |r| r.tries);
        let tries = prior + 1;
        let exhausted = tries >= TRANSIENT_TRIES;
        f.attempts.retain(|r| !(r.pair == pair && r.kind == "handoff"));
        let state = if exhausted { "failed" } else { "refused" };
        f.attempts.push(Record { pair: pair.into(), kind: "handoff".into(), state: state.into(), pid, at_ms: now_ms(), detail: detail.into(), tries });
        let excess = f.attempts.len().saturating_sub(MAX_RECORDS);
        f.attempts.drain(..excess);
        self.save(&f)?;
        Ok(exhausted)
    }

    /// D19: records one ptyd death and answers how many fall inside [`DEATH_WINDOW`], this one included.
    pub fn record_death(&self, at_ms: u64) -> io::Result<usize> {
        let mut f = self.load().map_err(io::Error::other)?;
        let floor = at_ms.saturating_sub(DEATH_WINDOW.as_millis() as u64);
        f.deaths.retain(|t| *t > floor && *t <= at_ms);
        f.deaths.push(at_ms);
        self.save(&f)?;
        Ok(f.deaths.len())
    }

    /// Deaths older than [`DEATH_WINDOW`] are dropped at each start (§7).
    pub fn prune_deaths(&self, now_ms: u64) -> io::Result<()> {
        let mut f = self.load().map_err(io::Error::other)?;
        let floor = now_ms.saturating_sub(DEATH_WINDOW.as_millis() as u64);
        let n = f.deaths.len();
        f.deaths.retain(|t| *t > floor);
        if f.deaths.len() != n { self.save(&f) } else { Ok(()) }
    }

    /// A handoff that failed (or was found `started` at this start) no earlier than `since_ms`: the cause of the
    /// sessions lost with it is `handoff_failed`, also in the muyad that starts after the one that tried.
    pub fn handoff_failed_since(&self, since_ms: u64) -> bool {
        self.load().is_ok_and(|f| f.attempts.iter().any(|r| r.kind == "handoff" && r.state == "failed" && r.at_ms >= since_ms))
    }

    /// AC49: the newest handoff record is `failed`. Kept by the file, so a muyad started after the failure still reports
    /// it although launchd restarted ptyd from the new image and nothing is deferred; an unreadable file counts as failed.
    pub fn last_handoff_failed(&self) -> bool {
        self.load().map_or(true, |f| f.attempts.iter().rev().find(|r| r.kind == "handoff").is_some_and(|r| r.state == "failed"))
    }

    /// A `started` record found by a starting muyad means the previous one died during the attempt (D19).
    pub fn fail_started(&self) -> io::Result<usize> {
        let mut f = self.load().map_err(io::Error::other)?;
        let mut n = 0;
        for r in f.attempts.iter_mut().filter(|r| r.state == "started") {
            r.state = "failed".into();
            r.detail = "muyad restarted during the attempt".into();
            n += 1;
        }
        if n > 0 {
            self.save(&f)?;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_latch_bounds_transient_refusals_across_retries() {
        let dir = tempfile::tempdir().unwrap();
        let l = Latch::in_dir(dir.path());
        for n in 1..TRANSIENT_TRIES {
            l.record("p", "handoff", "started", 1, "").unwrap();
            assert!(!l.refuse("p", 1, "probe").unwrap(), "try {n} may be retried");
            let r = l.state("p", "handoff").unwrap().unwrap();
            assert_eq!((r.state.as_str(), r.tries, r.retry_due()), ("refused", n, false));
        }
        l.record("p", "handoff", "started", 1, "").unwrap();
        assert!(l.refuse("p", 1, "probe").unwrap());
        assert_eq!(l.state("p", "handoff").unwrap().unwrap().state, "failed");
    }

    /// D19: deaths are counted inside 10 minutes only and pruned; the file keeps its attempts.
    #[test]
    fn handoff_latch_counts_ptyd_deaths_in_ten_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let l = Latch::in_dir(dir.path());
        l.record("p", "handoff", "failed", 7, "x").unwrap();
        let t = 10_000_000;
        assert_eq!(l.record_death(t - 1_000_000).unwrap(), 1);
        assert_eq!(l.record_death(t - 300_000).unwrap(), 1, "the first is older than 10 minutes by now");
        assert_eq!(l.record_death(t - 100_000).unwrap(), 2);
        assert_eq!(l.record_death(t).unwrap(), DEATHS_TO_SUSPEND);
        l.prune_deaths(t + 450_000).unwrap();
        assert_eq!(l.load().unwrap().deaths, vec![t - 100_000, t]);
        assert_eq!(l.load().unwrap().attempts.len(), 1);
        assert!(l.handoff_failed_since(0) && !l.handoff_failed_since(u64::MAX));
    }

    /// AC49: the newest handoff record decides; idle records do not count; an unreadable file reports failed.
    #[test]
    fn handoff_latch_reports_the_newest_handoff_failure() {
        let dir = tempfile::tempdir().unwrap();
        let l = Latch::in_dir(dir.path());
        assert!(!l.last_handoff_failed(), "no file");
        l.record("a", "handoff", "failed", 1, "").unwrap();
        l.record("a", "idle", "ok", 1, "").unwrap();
        assert!(l.last_handoff_failed());
        l.record("b", "handoff", "ok", 2, "").unwrap();
        assert!(!l.last_handoff_failed());
        l.record("c", "handoff", "started", 3, "").unwrap();
        assert!(!l.last_handoff_failed(), "in flight is not failed");
        l.fail_started().unwrap();
        assert!(l.last_handoff_failed());
        std::fs::write(&l.path, b"{not json").unwrap();
        assert!(l.last_handoff_failed());
    }

    #[test]
    fn handoff_latch_records_and_fails_started_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let l = Latch::in_dir(dir.path());
        assert_eq!(l.state("p", "handoff").unwrap(), None);
        l.record("p", "handoff", "started", 7, "").unwrap();
        assert_eq!(l.state("p", "handoff").unwrap().unwrap().state, "started");
        assert_eq!(l.fail_started().unwrap(), 1);
        assert_eq!(l.state("p", "handoff").unwrap().unwrap().state, "failed");
        assert_eq!(l.state("p", "idle").unwrap(), None, "kinds are separate");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&l.path).unwrap().permissions().mode() & 0o777, 0o600);
        for i in 0..100 {
            l.record(&format!("q{i}"), "idle", "ok", 1, "").unwrap();
        }
        assert_eq!(l.load().unwrap().attempts.len(), MAX_RECORDS);
    }

    #[test]
    fn handoff_latch_never_overwrites_a_file_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        let l = Latch::in_dir(dir.path());
        let future = r#"{"schema":9,"attempts":[]}"#;
        std::fs::write(&l.path, future).unwrap();
        assert!(l.load().is_err());
        assert!(l.record("p", "handoff", "started", 1, "").is_err());
        assert_eq!(std::fs::read_to_string(&l.path).unwrap(), future);
    }
}
