//! The daemon-owned session registry (P2.1, P2.3, D6, D18, D22): what runs and how to resume it, so a restore needs
//! neither the app nor ptyd. It never holds environment values; an entry goes on Close or when a pre-1.4 adoption
//! proves the process it named is gone (L2).

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub const REGISTRY_FILE: &str = "session-registry.json";
/// Touched every [`LIVENESS_EVERY`]; its mtime is the teardown time when no `teardown_at` was written (D18).
pub const LIVENESS_FILE: &str = "muyad.alive";
/// `flock`ed around each write, so a muyad and its successor never interleave their renames.
pub const REGISTRY_LOCK_FILE: &str = "session-registry.lock";
pub const SCHEMA: u16 = 1;
pub const LIVENESS_EVERY: Duration = Duration::from_secs(5);
/// D18 grace window: an exit this close to the teardown is counted as caused by it.
pub const GRACE_MS: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Live,
    PendingRestore,
    Spawning,
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Shell,
    Claude,
    Codex,
    Opencode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i32>,
    /// Start time of `pid` (µs since the epoch): a pre-1.4 ptyd lists no uuid, so `(id, pid, pid_started)` names it (P3.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_started: Option<u64>,
    /// The ptyd process (pid, start time µs) that listed `id`: ptyd ids are unique only within one ptyd process (L1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptyd_pid: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptyd_started: Option<u64>,
    pub cwd: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_argv: Option<Vec<String>>,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited_at: Option<u64>,
    /// `<key id>:<hex>` HMAC of [`resume_facts`], set by `sessions.annotate`: facts written to the file by anything
    /// else do not verify, and the restore runs a plain shell instead of the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts_mac: Option<String>,
}

/// Everything that decides what a restore runs, length-prefixed so no two entries encode alike; the uuid binds a tag
/// to its entry.
pub fn resume_facts(e: &Entry) -> Vec<u8> {
    fn put(out: &mut Vec<u8>, b: &[u8]) {
        out.extend_from_slice(&(b.len() as u64).to_le_bytes());
        out.extend_from_slice(b);
    }
    fn opt(out: &mut Vec<u8>, v: Option<&str>) {
        match v {
            None => out.push(0),
            Some(s) => {
                out.push(1);
                put(out, s.as_bytes());
            }
        }
    }
    let mut out = Vec::new();
    put(&mut out, e.uuid.as_bytes());
    put(&mut out, e.cwd.as_bytes());
    put(&mut out, match e.kind {
        Kind::Shell => b"shell",
        Kind::Claude => b"claude",
        Kind::Codex => b"codex",
        Kind::Opencode => b"opencode",
    });
    opt(&mut out, e.agent_session_id.as_deref());
    opt(&mut out, e.permission_mode.as_deref());
    match &e.resume_argv {
        None => out.push(0),
        Some(v) => {
            out.push(1);
            out.extend_from_slice(&(v.len() as u64).to_le_bytes());
            for t in v {
                put(&mut out, t.as_bytes());
            }
        }
    }
    out
}

pub fn format_mac(id: u64, tag: &[u8]) -> String {
    let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    format!("{id}:{hex}")
}

pub fn parse_mac(s: &str) -> Option<(u64, Vec<u8>)> {
    let (id, hex) = s.split_once(':')?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let tag = (0..32).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)).collect::<Result<Vec<u8>, _>>().ok()?;
    Some((id.parse().ok()?, tag))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Doc {
    schema: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    teardown_at: Option<u64>,
    /// The boot session ([`crate::restore::boot_session`]) of the last link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    boot_session: Option<String>,
    #[serde(default)]
    sessions: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restore: Option<Pass>,
}

/// `restore.status.cause` (§2.1): `reboot` only when the system booted after the teardown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Reboot,
    PtydLost,
    HandoffFailed,
}

impl Cause {
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(s.to_owned())).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub uuid: String,
    /// `spawn_failed`, `ptyd_unavailable`, `argv_refused` or `agent_missing` (§2.1).
    pub reason: String,
}

/// One restore pass (P2.2). Persisted so a muyad restart mid-pass keeps its cause, suspension and opt-out instead of
/// judging its own restart as a new loss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    pub cause: Cause,
    pub at: u64,
    #[serde(default)]
    pub uuids: Vec<String>,
    /// D19: three ptyd deaths within 10 minutes; nothing spawns until `Restore now`.
    #[serde(default)]
    pub suspended: bool,
    /// `Restore now` was pressed for this pass: suspension and the reboot opt-out no longer hold it back.
    #[serde(default)]
    pub released: bool,
    #[serde(default)]
    pub failed: Vec<Failure>,
}

// ---- D18 restore rule (pure) ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Restore,
    /// Not restored; dropped after the restore pass (D18).
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeardownSource {
    Sigterm,
    Liveness,
    LinkLost,
}

/// D18: at a start, `teardown_at` else the liveness marker; while this muyad keeps running, the moment the link was lost.
pub fn teardown_time(at_start: bool, teardown_at: Option<u64>, liveness: Option<u64>, link_lost: Option<u64>) -> Option<(u64, TeardownSource)> {
    if at_start {
        teardown_at.map(|t| (t, TeardownSource::Sigterm)).or(liveness.map(|t| (t, TeardownSource::Liveness)))
    } else {
        link_lost.map(|t| (t, TeardownSource::LinkLost))
    }
}

/// D18 for an entry ptyd no longer holds: still-live entries always come back; an exit comes back iff it happened no
/// earlier than 10 s before the teardown. Without a reference point the rule errs toward restoring.
pub fn restore_rule(state: State, exited_at: Option<u64>, teardown: Option<u64>) -> Decision {
    match (state, exited_at, teardown) {
        (State::Exited, Some(e), Some(t)) if e.saturating_add(GRACE_MS) < t => Decision::Drop,
        _ => Decision::Restore,
    }
}

// ---- P2.3 dedupe (pure) --------------------------------------------------------------------------------------------

/// What identifies a session for dedupe. The folder is carried for logs only: it never decides (D10, AC17).
#[derive(Debug, Clone, Copy)]
pub struct Ident<'a> {
    pub uuid: &'a str,
    pub agent_session_id: Option<&'a str>,
    pub cwd: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dup {
    SameUuid,
    SameAgentSession,
}

/// For each candidate in order: `None` = restore it, `Some(why)` = it duplicates a live session or an earlier
/// candidate. By UUID first, then by agent session id; never by folder alone.
pub fn dedupe(candidates: &[Ident<'_>], live: &[Ident<'_>]) -> Vec<Option<Dup>> {
    let mut uuids: std::collections::HashSet<&str> = live.iter().map(|l| l.uuid).collect();
    let mut agents: std::collections::HashSet<&str> = live.iter().filter_map(|l| l.agent_session_id.filter(|a| !a.is_empty())).collect();
    candidates
        .iter()
        .map(|c| {
            if !uuids.insert(c.uuid) {
                return Some(Dup::SameUuid);
            }
            match c.agent_session_id.filter(|a| !a.is_empty()) {
                Some(a) if !agents.insert(a) => Some(Dup::SameAgentSession),
                _ => None,
            }
        })
        .collect()
}

// ---- sessions.annotate allow-list (pure) ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotate {
    pub uuid: String,
    pub kind: Kind,
    #[serde(default)]
    pub agent_session_id: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub resume_argv: Option<Vec<String>>,
}

const CLAUDE_MODES: [&str; 4] = ["manual", "acceptEdits", "plan", "auto"];
const CLAUDE_BYPASS: &str = "bypass";
const CLAUDE_BYPASS_FLAG: &str = "--dangerously-skip-permissions";
const CODEX_MODES: [&str; 5] = ["default", "readOnly", "workspace", "review", "bypass"];
/// The app's opencode mode table (`NewAgentCommand.opencodeModes`).
const OPENCODE_MODES: [&str; 5] = ["default", "ask", "acceptEdits", "plan", "bypass"];

/// The id lands as a bare argv word after `--resume` / `resume`: a leading '-' would be parsed as an option there.
fn safe_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// D22 allow-list: `claude --resume <id> [<mode flag>]` and `codex resume <id>`, the id equal to the annotated agent
/// session id and the mode flag equal to the annotated mode. Anything else is refused.
pub fn validate(a: &Annotate) -> Result<(), String> {
    let bad = |why: &str| Err(format!("BadRequest: {why}"));
    if !muya_proto::is_uuid(&a.uuid) {
        return bad("uuid is not a session uuid");
    }
    if let Some(id) = &a.agent_session_id
        && !safe_id(id)
    {
        return bad("agent_session_id must start with a letter or digit and hold only letters, digits, '-' and '_' (1-128)");
    }
    match a.kind {
        Kind::Shell => {
            if a.agent_session_id.is_some() || a.permission_mode.is_some() || a.resume_argv.is_some() {
                return bad("a shell has no agent session, mode or resume argv");
            }
        }
        Kind::Claude => {
            if let Some(m) = &a.permission_mode
                && !(CLAUDE_MODES.contains(&m.as_str()) || m == CLAUDE_BYPASS)
            {
                return bad("unknown claude permission mode");
            }
        }
        Kind::Codex => {
            if let Some(m) = &a.permission_mode
                && !CODEX_MODES.contains(&m.as_str())
            {
                return bad("unknown codex permission mode");
            }
        }
        Kind::Opencode => {
            if let Some(m) = &a.permission_mode
                && !OPENCODE_MODES.contains(&m.as_str())
            {
                return bad("unknown opencode permission mode");
            }
        }
    }
    let Some(argv) = &a.resume_argv else { return Ok(()) };
    let Some(id) = a.agent_session_id.as_deref() else { return bad("resume_argv needs agent_session_id") };
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let ok = match (a.kind, argv.as_slice()) {
        (Kind::Claude, ["claude", "--resume", rid, flag @ ..]) if *rid == id => {
            let mode = a.permission_mode.as_deref();
            match flag {
                [] => mode.is_none(),
                [f] => *f == CLAUDE_BYPASS_FLAG && mode == Some(CLAUDE_BYPASS),
                ["--permission-mode", m] => CLAUDE_MODES.contains(m) && mode == Some(*m),
                _ => false,
            }
        }
        (Kind::Codex, ["codex", "resume", rid]) => *rid == id,
        (Kind::Opencode, ["opencode", "--session", rid]) => *rid == id,
        _ => false,
    };
    if ok { Ok(()) } else { bad("resume_argv is not on the allow-list (`claude --resume <id> <mode flag>`, `codex resume <id>`, `opencode --session <id>`)") }
}

// ---- the registry --------------------------------------------------------------------------------------------------

/// How the previous ptyd link ended, for the next link's judgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEnd {
    Lost(u64),
    Planned,
}

/// Test seam for the write path (AC26): a full disk, or a kill between the temp write and the rename.
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Enospc,
    CrashAfterTemp,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Reconciled {
    pub pending: Vec<String>,
    /// Pending now and `live` before this link: the D19 death signal.
    pub lost_live: Vec<String>,
    /// Pending now and `live` or `exited` before: a new loss, not a carried-over pending entry.
    pub newly_pending: Vec<String>,
    /// Exited before the grace window: not restored, dropped after the restore pass.
    pub not_restored: Vec<String>,
    pub teardown: Option<(u64, TeardownSource)>,
    /// The machine was restarted since the last link; `None` when the registry does not say which boot that was.
    pub rebooted: Option<bool>,
}

/// A session ptyd listed without a uuid (a ptyd below 1.4, or one spawned by an older muyad): P3.5 adoption input.
#[derive(Debug, Clone)]
pub struct Unnamed {
    pub id: u64,
    pub pid: i32,
    /// `None` for an exited session: its pid may already belong to another process.
    pub pid_started: Option<u64>,
    pub cwd: String,
    pub exited: bool,
}

/// Start time of `pid` in µs since the epoch (macOS `proc_pidinfo`), `None` when unreadable.
pub fn pid_start_time(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let rc = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (rc == size).then(|| info.pbi_start_tvsec.saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec))
}

/// Every uuid of a registry file that parses at this schema; `None` when it is missing, unparsable or newer (P3.4: then
/// nothing may be judged an orphan).
pub fn known_uuids(path: &Path) -> Option<std::collections::HashSet<String>> {
    let doc: Doc = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (doc.schema == SCHEMA).then(|| doc.sessions.into_iter().map(|e| e.uuid).collect())
}

#[derive(Debug, Clone)]
pub struct Held {
    pub uuid: String,
    pub id: u64,
    pub pid: i32,
    pub cwd: String,
    pub exited: bool,
}

struct Inner {
    doc: Doc,
    unreadable: bool,
    stale: bool,
    /// The doc came from a same-schema file: an empty start (missing or corrupt file) never judges an orphan.
    from_file: bool,
    /// The ptyd instance of the current link; `None` without one or when its start time is unreadable.
    ptyd: Option<(i32, u64)>,
    /// Read at load, before the liveness toucher starts; used once, by the first link.
    start_teardown: Option<(u64, TeardownSource)>,
    linked_once: bool,
    #[cfg(any(test, feature = "test-hooks"))]
    fault: Option<Fault>,
}

pub struct Registry {
    path: PathBuf,
    alive: PathBuf,
    inner: Mutex<Inner>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn mtime_ms(p: &Path) -> Option<u64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    m.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

impl Registry {
    /// Loads `session-registry.json` from `dir`. A higher schema is kept untouched and reported (`registry_unreadable`);
    /// an unparsable file is moved aside (`.corrupt-<ms>`) and an empty registry started.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(REGISTRY_FILE);
        let alive = dir.join(LIVENESS_FILE);
        let (doc, unreadable, from_file) = match std::fs::read(&path) {
            Err(_) => (Doc { schema: SCHEMA, ..Default::default() }, false, false),
            Ok(bytes) => {
                let schema = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|v| v.get("schema")?.as_u64());
                match schema {
                    Some(s) if s > SCHEMA as u64 => {
                        eprintln!("muyad: {REGISTRY_FILE} has schema {s}, newer than {SCHEMA}: left untouched, registry off");
                        (Doc { schema: SCHEMA, ..Default::default() }, true, false)
                    }
                    _ => match serde_json::from_slice::<Doc>(&bytes) {
                        Ok(mut d) if d.schema == SCHEMA => {
                            // The uuid names the scrollback file and the ptyd session: anything else was not written here.
                            let n = d.sessions.len();
                            d.sessions.retain(|e| muya_proto::is_uuid(&e.uuid));
                            if d.sessions.len() != n {
                                eprintln!("muyad: {REGISTRY_FILE}: {} entries without a session uuid dropped", n - d.sessions.len());
                            }
                            (d, false, true)
                        }
                        _ => {
                            let aside = path.with_extension(format!("json.corrupt-{}", now_ms()));
                            eprintln!("muyad: {REGISTRY_FILE} is unreadable; moved to {}", aside.display());
                            let _ = std::fs::rename(&path, aside);
                            (Doc { schema: SCHEMA, ..Default::default() }, false, false)
                        }
                    },
                }
            }
        };
        muya_core::scrollback::sweep_temps(&path);
        let start_teardown = teardown_time(true, doc.teardown_at, mtime_ms(&alive), None);
        let inner = Inner {
            doc,
            unreadable,
            stale: false,
            from_file,
            ptyd: None,
            start_teardown,
            linked_once: false,
            #[cfg(any(test, feature = "test-hooks"))]
            fault: None,
        };
        Self { path, alive, inner: Mutex::new(inner) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn unreadable(&self) -> bool {
        self.inner.lock().unwrap().unreadable
    }

    pub fn stale(&self) -> bool {
        self.inner.lock().unwrap().stale
    }

    /// The uuids the scrollback GC must keep; `None` (judge nothing) while the registry is unreadable, stale or was not
    /// loaded from a same-schema file.
    pub fn gc_known(&self) -> Option<std::collections::HashSet<String>> {
        let inner = self.inner.lock().unwrap();
        (!inner.unreadable && !inner.stale && inner.from_file).then(|| inner.doc.sessions.iter().map(|e| e.uuid.clone()).collect())
    }

    /// Called at each link with ptyd's pid; entries spawned, adopted or held from now on are stamped with it.
    pub fn set_ptyd(&self, pid: Option<i32>) {
        self.set_ptyd_instance(pid.and_then(|p| Some((p, pid_start_time(p)?))));
    }

    /// [`Registry::set_ptyd`] with the start time given (tests pin it).
    pub fn set_ptyd_instance(&self, ptyd: Option<(i32, u64)>) {
        self.inner.lock().unwrap().ptyd = ptyd;
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_fault(&self, f: Option<Fault>) {
        self.inner.lock().unwrap().fault = f;
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.inner.lock().unwrap().doc.sessions.clone()
    }

    pub fn get(&self, uuid: &str) -> Option<Entry> {
        self.inner.lock().unwrap().doc.sessions.iter().find(|e| e.uuid == uuid).cloned()
    }

    pub fn start_teardown(&self) -> Option<(u64, TeardownSource)> {
        self.inner.lock().unwrap().start_teardown
    }

    /// Atomic write (temp, fsync, rename). Failure keeps the previous file and sets `registry_stale`; a higher-schema
    /// file is never overwritten.
    fn persist(&self, inner: &mut Inner) {
        if inner.unreadable {
            return;
        }
        #[cfg(any(test, feature = "test-hooks"))]
        let fault = inner.fault;
        let mut tmp_left = None;
        let res = (|| -> io::Result<()> {
            use std::io::Write;
            let body = serde_json::to_vec_pretty(&inner.doc).map_err(io::Error::other)?;
            #[cfg(any(test, feature = "test-hooks"))]
            if fault == Some(Fault::Enospc) {
                return Err(io::Error::from_raw_os_error(libc::ENOSPC));
            }
            let _lock = muya_core::scrollback::lock_file(&self.path.with_file_name(REGISTRY_LOCK_FILE))?;
            let (tmp, mut f) = muya_core::scrollback::create_private_temp(&self.path)?;
            tmp_left = Some(tmp.clone());
            f.write_all(&body)?;
            f.sync_all()?;
            #[cfg(any(test, feature = "test-hooks"))]
            if fault == Some(Fault::CrashAfterTemp) {
                tmp_left = None;
                return Err(io::Error::other("killed between the temp write and the rename"));
            }
            std::fs::rename(&tmp, &self.path)?;
            tmp_left = None;
            Ok(())
        })();
        match res {
            Ok(()) => inner.stale = false,
            Err(e) => {
                if let Some(t) = tmp_left {
                    let _ = std::fs::remove_file(t);
                }
                if !inner.stale {
                    eprintln!("muyad: {REGISTRY_FILE} not written ({e}); keeping the previous file, will retry");
                }
                inner.stale = true;
            }
        }
    }

    fn change<T>(&self, f: impl FnOnce(&mut Doc) -> T) -> T {
        let mut inner = self.inner.lock().unwrap();
        let out = f(&mut inner.doc);
        self.persist(&mut inner);
        out
    }

    /// Retries a failed write (called from the liveness tick: the backoff is that period).
    pub fn retry_if_stale(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.stale {
            self.persist(&mut inner);
        }
    }

    /// Spawn argv and env are not stored: they may carry secrets, and resume facts come only through annotate (D22).
    pub fn on_spawn(&self, uuid: &str, id: u64, pid: i32, cwd: &str) {
        self.on_spawn_started(uuid, id, pid, pid_start_time(pid), cwd)
    }

    /// [`Registry::on_spawn`] with the leader's start time given (tests pin it).
    pub fn on_spawn_started(&self, uuid: &str, id: u64, pid: i32, pid_started: Option<u64>, cwd: &str) {
        let here = self.inner.lock().unwrap().ptyd;
        self.change(|d| match d.sessions.iter_mut().find(|e| e.uuid == uuid) {
            Some(e) => {
                e.state = State::Live;
                (e.id, e.pid, e.pid_started, e.exited_at) = (Some(id), Some(pid), pid_started, None);
                (e.ptyd_pid, e.ptyd_started) = (here.map(|h| h.0), here.map(|h| h.1));
            }
            None => d.sessions.push(Entry {
                uuid: uuid.to_owned(),
                id: Some(id),
                pid: Some(pid),
                pid_started,
                ptyd_pid: here.map(|h| h.0),
                ptyd_started: here.map(|h| h.1),
                cwd: cwd.to_owned(),
                kind: Kind::Shell,
                agent_session_id: None,
                permission_mode: None,
                resume_argv: None,
                state: State::Live,
                exited_at: None,
                facts_mac: None,
            }),
        })
    }

    /// The program exited: the entry stays (`exited`, `exited_at`) until an explicit Close (D18).
    pub fn on_exit(&self, uuid: &str, at_ms: u64) {
        self.change(|d| {
            if let Some(e) = d.sessions.iter_mut().find(|e| e.uuid == uuid && e.state != State::Exited) {
                e.state = State::Exited;
                e.exited_at = Some(at_ms);
            }
        })
    }

    /// Explicit Close (D18); [`Registry::adopt`] also drops a superseded live entry.
    pub fn remove(&self, uuid: &str) -> bool {
        self.change(|d| {
            let n = d.sessions.len();
            d.sessions.retain(|e| e.uuid != uuid);
            n != d.sessions.len()
        })
    }

    /// `sign` MACs the new facts ([`resume_facts`]); `None` (no key) leaves the entry unsigned, so it restores as a shell.
    pub fn annotate(&self, a: &Annotate, sign: impl FnOnce(&[u8]) -> Option<(u64, [u8; 32])>) -> Result<(), String> {
        validate(a)?;
        let apply = |e: &mut Entry| {
            e.kind = a.kind;
            e.agent_session_id = a.agent_session_id.clone();
            e.permission_mode = a.permission_mode.clone();
            e.resume_argv = a.resume_argv.clone();
        };
        // Signed outside the registry lock: the key's mutex can be held by a scrollback fsync.
        let Some(mut signed) = self.get(&a.uuid) else { return Err("NoSuchSession: no session with that uuid".to_string()) };
        apply(&mut signed);
        let facts = resume_facts(&signed);
        let mac = sign(&facts).map(|(id, tag)| format_mac(id, &tag));
        self.change(|d| match d.sessions.iter_mut().find(|e| e.uuid == a.uuid) {
            Some(e) => {
                apply(e);
                e.facts_mac = if resume_facts(e) == facts { mac } else { None };
                Ok(())
            }
            None => Err("NoSuchSession: no session with that uuid".to_string()),
        })
    }

    /// P3.5: the uuid of the entry with the same `(id, pid)` under this ptyd process (ids never repeat in one) or the same
    /// `(id, pid, pid_started)`, else a new one; never one of `taken`. Unreadable registry: `None` for all.
    pub fn adopt(&self, unnamed: &[Unnamed], taken: &[String]) -> Vec<Option<String>> {
        let mut inner = self.inner.lock().unwrap();
        if inner.unreadable || unnamed.is_empty() {
            return vec![None; unnamed.len()];
        }
        let here = inner.ptyd;
        let now = now_ms();
        let mut claimed: Vec<String> = Vec::new();
        let mut changed = false;
        let mut out = Vec::with_capacity(unnamed.len());
        let doc = &mut inner.doc;
        for u in unnamed {
            let same = |e: &Entry| {
                let same_ptyd = here.is_some() && (e.ptyd_pid, e.ptyd_started) == (here.map(|h| h.0), here.map(|h| h.1));
                e.id == Some(u.id)
                    && e.pid == Some(u.pid)
                    && !taken.contains(&e.uuid)
                    && !claimed.contains(&e.uuid)
                    && (same_ptyd || (u.pid_started.is_some() && e.pid_started == u.pid_started))
            };
            let uuid = match doc.sessions.iter_mut().find(|e| same(e)) {
                Some(e) => {
                    let before = e.clone();
                    if u.exited && e.state != State::Exited {
                        (e.state, e.exited_at) = (State::Exited, Some(now));
                    }
                    if u.pid_started.is_some() && e.pid_started.is_none() {
                        e.pid_started = u.pid_started;
                    }
                    if let Some((p, t)) = here {
                        (e.ptyd_pid, e.ptyd_started) = (Some(p), Some(t));
                    }
                    changed |= *e != before;
                    e.uuid.clone()
                }
                None => {
                    // L2: the process a stale entry named is gone; left live without an id it would come back as a ghost.
                    let stale = |e: &Entry| e.id == Some(u.id) && e.pid == Some(u.pid) && !taken.contains(&e.uuid) && !claimed.contains(&e.uuid);
                    doc.sessions.retain(|e| !(stale(e) && e.state != State::Exited));
                    for e in doc.sessions.iter_mut().filter(|e| stale(e)) {
                        (e.id, e.pid, e.pid_started, e.ptyd_pid, e.ptyd_started) = (None, None, None, None, None);
                    }
                    let uuid = muya_proto::uuid_v4_from(rand::random::<[u8; 16]>());
                    doc.sessions.push(Entry {
                        uuid: uuid.clone(),
                        id: Some(u.id),
                        pid: Some(u.pid),
                        pid_started: u.pid_started,
                        ptyd_pid: here.map(|h| h.0),
                        ptyd_started: here.map(|h| h.1),
                        cwd: u.cwd.clone(),
                        kind: Kind::Shell,
                        agent_session_id: None,
                        permission_mode: None,
                        resume_argv: None,
                        state: if u.exited { State::Exited } else { State::Live },
                        exited_at: u.exited.then_some(now),
                        facts_mac: None,
                    });
                    changed = true;
                    uuid
                }
            };
            claimed.push(uuid.clone());
            out.push(Some(uuid));
        }
        if changed {
            self.persist(&mut inner);
        }
        out
    }

    /// `pending_restore → spawning`, persisted before the caller spawns. `false` = not pending (already `live` or
    /// `spawning`, or unknown): the caller must not spawn, so one UUID is never spawned twice.
    pub fn begin_spawn(&self, uuid: &str) -> bool {
        self.change(|d| match d.sessions.iter_mut().find(|e| e.uuid == uuid) {
            Some(e) if e.state == State::PendingRestore => {
                e.state = State::Spawning;
                true
            }
            _ => false,
        })
    }

    pub fn spawn_failed(&self, uuid: &str) {
        self.change(|d| {
            if let Some(e) = d.sessions.iter_mut().find(|e| e.uuid == uuid && e.state == State::Spawning) {
                e.state = State::PendingRestore;
            }
        })
    }

    pub fn drop_entries(&self, uuids: &[String]) {
        self.change(|d| d.sessions.retain(|e| !(e.state == State::Exited && uuids.contains(&e.uuid))))
    }

    /// No-op until the first link has judged the previous teardown: a muyad that never linked must not move it.
    pub fn record_teardown(&self, at_ms: u64) {
        let mut inner = self.inner.lock().unwrap();
        if inner.linked_once {
            inner.doc.teardown_at = Some(at_ms);
            self.persist(&mut inner);
        }
    }

    /// Same guard as [`Registry::record_teardown`]; also retries a stale write.
    pub fn touch_liveness(&self) {
        use std::os::unix::fs::OpenOptionsExt;
        if !self.inner.lock().unwrap().linked_once {
            return;
        }
        if let Ok(f) = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(&self.alive) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        self.retry_if_stale();
    }

    /// `spawning` never survives a link (its spawn either reached ptyd or did not); `teardown_at` is consumed in the
    /// same write, so a crash in between cannot judge the next start against a fresh marker.
    pub fn reconcile(&self, held: &[Held], link_end: Option<LinkEnd>) -> Reconciled {
        let mut inner = self.inner.lock().unwrap();
        let first = !inner.linked_once;
        inner.linked_once = true;
        let lost_at = match link_end {
            Some(LinkEnd::Lost(t)) => Some(t),
            _ => None,
        };
        // D7 / D19: an idle replacement is planned; the exited sessions it outlived stay exited, never restored.
        // Planned is set only by an earlier link of this process, also a 1.3 one that was never reconciled (P3.5).
        let planned = link_end == Some(LinkEnd::Planned);
        let teardown = if first { inner.start_teardown } else { teardown_time(false, None, None, lost_at) };
        let now = now_ms();
        let here = inner.ptyd;
        let mut out = Reconciled { teardown, ..Default::default() };
        let doc = &mut inner.doc;
        if let Some(boot) = crate::restore::boot_session() {
            out.rebooted = doc.boot_session.as_ref().map(|b| *b != boot);
            doc.boot_session = Some(boot);
        }
        for h in held {
            match doc.sessions.iter_mut().find(|e| e.uuid == h.uuid) {
                Some(e) => {
                    if e.pid != Some(h.pid) {
                        e.pid_started = None;
                    }
                    (e.id, e.pid) = (Some(h.id), Some(h.pid));
                    (e.ptyd_pid, e.ptyd_started) = (here.map(|h| h.0), here.map(|h| h.1));
                    if h.exited {
                        if e.state != State::Exited {
                            e.state = State::Exited;
                            e.exited_at = Some(now);
                        }
                    } else {
                        e.state = State::Live;
                        e.exited_at = None;
                    }
                }
                None => doc.sessions.push(Entry {
                    uuid: h.uuid.clone(),
                    id: Some(h.id),
                    pid: Some(h.pid),
                    pid_started: None,
                    ptyd_pid: here.map(|h| h.0),
                    ptyd_started: here.map(|h| h.1),
                    cwd: h.cwd.clone(),
                    kind: Kind::Shell,
                    agent_session_id: None,
                    permission_mode: None,
                    resume_argv: None,
                    state: if h.exited { State::Exited } else { State::Live },
                    exited_at: h.exited.then_some(now),
                    facts_mac: None,
                }),
            }
        }
        let t = teardown.map(|(t, _)| t);
        for e in doc.sessions.iter_mut().filter(|e| !held.iter().any(|h| h.uuid == e.uuid)) {
            (e.id, e.pid, e.pid_started, e.ptyd_pid, e.ptyd_started) = (None, None, None, None, None);
            if planned && e.state == State::Exited {
                continue;
            }
            let prior = e.state;
            match restore_rule(e.state, e.exited_at, t) {
                Decision::Restore => {
                    e.state = State::PendingRestore;
                    out.pending.push(e.uuid.clone());
                    if prior == State::Live {
                        out.lost_live.push(e.uuid.clone());
                    }
                    if matches!(prior, State::Live | State::Exited) {
                        out.newly_pending.push(e.uuid.clone());
                    }
                }
                Decision::Drop => out.not_restored.push(e.uuid.clone()),
            }
        }
        if first {
            doc.teardown_at = None;
        }
        self.persist(&mut inner);
        drop(inner);
        if first {
            self.touch_liveness();
        }
        out
    }

    /// Records the pass after a reconcile: a new loss opens (or extends) it with `cause`; carried-over pending entries
    /// keep the pass they belong to. Suspension is sticky until `Restore now` or until nothing of the pass is pending.
    pub fn note_pending(&self, cause: Cause, newly: &[String], suspend: bool) {
        self.change(|d| {
            let pending: Vec<String> = d.sessions.iter().filter(|e| matches!(e.state, State::PendingRestore | State::Spawning)).map(|e| e.uuid.clone()).collect();
            if pending.is_empty() && newly.is_empty() {
                return;
            }
            let open = d.restore.take().filter(|p| p.uuids.iter().any(|u| pending.contains(u)));
            let mut pass = match (open, newly.is_empty()) {
                (Some(p), true) => p,
                (open, _) => {
                    let held = open.as_ref().is_some_and(|p| p.suspended && !p.released);
                    let mut uuids: Vec<String> = open.map(|p| p.uuids).unwrap_or_default();
                    uuids.retain(|u| d.sessions.iter().any(|e| &e.uuid == u));
                    Pass { cause, at: now_ms(), uuids, suspended: held, released: false, failed: Vec::new() }
                }
            };
            pass.suspended |= suspend;
            for u in pending {
                if !pass.uuids.contains(&u) {
                    pass.uuids.push(u);
                }
            }
            d.restore = Some(pass);
        })
    }

    pub fn pass(&self) -> Option<Pass> {
        self.inner.lock().unwrap().doc.restore.clone()
    }

    /// `Restore now`: lifts suspension and the reboot opt-out for this pass and retries its failures.
    pub fn release(&self) {
        self.change(|d| {
            if let Some(p) = d.restore.as_mut() {
                p.suspended = false;
                p.released = true;
                p.failed.clear();
            }
        })
    }

    /// A failed entry is terminal for the pass (not pending), so an app that begins on "pending > 0" cannot loop on it.
    pub fn fail(&self, uuid: &str, reason: &str) {
        self.change(|d| {
            if let Some(p) = d.restore.as_mut() {
                p.failed.retain(|f| f.uuid != uuid);
                p.failed.push(Failure { uuid: uuid.to_owned(), reason: reason.to_owned() });
            }
        })
    }

    /// Close by UUID of an entry with no running session (P2.2 open item): atomic with `begin_spawn`, so a restore
    /// that has not claimed it yet never will, and one that has makes this refuse.
    pub fn remove_if_idle(&self, uuid: &str) -> Result<(), String> {
        self.change(|d| {
            let Some(i) = d.sessions.iter().position(|e| e.uuid == uuid) else { return Err("NoSuchSession: no session with that uuid".to_string()) };
            match d.sessions[i].state {
                State::PendingRestore | State::Exited => {
                    d.sessions.remove(i);
                    if let Some(p) = d.restore.as_mut() {
                        p.uuids.retain(|u| u != uuid);
                        p.failed.retain(|f| f.uuid != uuid);
                    }
                    Ok(())
                }
                State::Spawning => Err("BadRequest: the session is being restored; close it once it appears".to_string()),
                State::Live => Err("BadRequest: the session is running; close it by its id".to_string()),
            }
        })
    }

    /// `(total, done, pending)` of the current pass; failed entries count as neither done nor pending.
    pub fn counts(&self) -> (usize, usize, usize) {
        let inner = self.inner.lock().unwrap();
        let d = &inner.doc;
        let failed: Vec<&str> = d.restore.as_ref().map(|p| p.failed.iter().map(|f| f.uuid.as_str()).collect()).unwrap_or_default();
        let pending = d.sessions.iter().filter(|e| matches!(e.state, State::PendingRestore | State::Spawning) && !failed.contains(&e.uuid.as_str())).count();
        let Some(p) = &d.restore else { return (0, 0, pending) };
        let mut total = 0;
        let mut done = 0;
        for u in &p.uuids {
            let Some(e) = d.sessions.iter().find(|e| &e.uuid == u) else { continue };
            total += 1;
            if matches!(e.state, State::Live | State::Exited) && !failed.contains(&u.as_str()) {
                done += 1;
            }
        }
        (total, done, pending)
    }

    /// `sessions.registry` without link facts (`ptyd_linked: false`): see [`Registry::wire_with`].
    pub fn wire(&self) -> serde_json::Value {
        self.wire_with(false, 0)
    }

    /// `ptyd_linked`: list and adoption of the current link are done; `unadopted`: live sessions still without a uuid.
    /// The app migrates and collects UI state only when linked, adopted and readable (P3.3, P3.4).
    pub fn wire_with(&self, ptyd_linked: bool, unadopted: usize) -> serde_json::Value {
        let inner = self.inner.lock().unwrap();
        let sessions: Vec<serde_json::Value> = inner
            .doc
            .sessions
            .iter()
            .map(|e| {
                serde_json::json!({
                    "uuid": e.uuid, "id": e.id, "pid": e.pid, "cwd": e.cwd, "kind": e.kind,
                    "agent_session_id": e.agent_session_id, "state": e.state,
                })
            })
            .collect();
        serde_json::json!({
            "schema": SCHEMA, "sessions": sessions, "unreadable": inner.unreadable, "stale": inner.stale,
            "ptyd_linked": ptyd_linked, "unadopted": unadopted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
    const B: &str = "11111111-2222-4333-8444-555555555555";
    const C: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn temps(d: &tempfile::TempDir) -> usize {
        std::fs::read_dir(d.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".session-registry.json.tmp-")).count()
    }

    fn held(uuid: &str, id: u64) -> Held {
        Held { uuid: uuid.into(), id, pid: 100 + id as i32, cwd: "/w".into(), exited: false }
    }

    #[test]
    fn registry_schema_1_round_trip() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w/a");
        r.on_spawn(B, 2, 102, "/w/a");
        let ann = Annotate {
            uuid: B.into(),
            kind: Kind::Claude,
            agent_session_id: Some("conv-1".into()),
            permission_mode: Some("plan".into()),
            resume_argv: Some(vec!["claude".into(), "--resume".into(), "conv-1".into(), "--permission-mode".into(), "plan".into()]),
        };
        r.annotate(&ann, |_| Some((1, [7; 32]))).unwrap();
        r.on_exit(A, 5_000);
        let again = Registry::load(d.path());
        assert_eq!(again.entries(), r.entries());
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(r.path()).unwrap()).unwrap();
        assert_eq!(v["schema"], 1);
        assert_eq!(v["sessions"][0]["state"], "exited");
        assert_eq!(v["sessions"][0]["exited_at"], 5_000);
        assert_eq!(v["sessions"][1]["kind"], "claude");
        assert_eq!(v["sessions"][1]["resume_argv"][4], "plan");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(r.path()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn registry_atomic_write_survives_a_kill_between_temp_and_rename() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        let before = std::fs::read(r.path()).unwrap();
        r.set_fault(Some(Fault::CrashAfterTemp));
        r.on_spawn(B, 2, 102, "/w");
        assert_eq!(temps(&d), 1, "the temp file was written");
        assert_eq!(std::fs::read(r.path()).unwrap(), before, "the previous file is untouched");
        // The next start reads the previous file and ignores the temp file.
        let again = Registry::load(d.path());
        assert_eq!(again.entries().len(), 1);
        assert_eq!(again.entries()[0].uuid, A);
    }

    #[test]
    fn registry_enospc_keeps_the_previous_file_and_sets_stale() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        let before = std::fs::read(r.path()).unwrap();
        r.set_fault(Some(Fault::Enospc));
        r.on_spawn(B, 2, 102, "/w");
        assert!(r.stale());
        assert_eq!(std::fs::read(r.path()).unwrap(), before);
        assert_eq!(temps(&d), 0);
        // Space comes back: the retry writes the full state and clears the flag.
        r.set_fault(None);
        r.retry_if_stale();
        assert!(!r.stale());
        assert_eq!(Registry::load(d.path()).entries().len(), 2);
    }

    #[test]
    fn registry_unknown_higher_schema_is_not_overwritten() {
        let d = dir();
        let p = d.path().join(REGISTRY_FILE);
        let future = br#"{"schema":2,"sessions":[{"uuid":"x","whatever":true}],"new_field":1}"#;
        std::fs::write(&p, future).unwrap();
        let r = Registry::load(d.path());
        assert!(r.unreadable());
        r.on_spawn(A, 1, 101, "/w");
        r.on_exit(A, 1);
        r.record_teardown(5);
        r.reconcile(&[held(A, 1)], None);
        r.touch_liveness();
        assert_eq!(std::fs::read(&p).unwrap(), future, "byte-identical afterwards");
        assert_eq!(r.wire()["unreadable"], true);
    }

    #[test]
    fn registry_corrupt_file_is_moved_aside() {
        let d = dir();
        std::fs::write(d.path().join(REGISTRY_FILE), b"{not json").unwrap();
        let r = Registry::load(d.path());
        assert!(!r.unreadable());
        let aside = std::fs::read_dir(d.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("corrupt"));
        assert!(aside);
    }

    #[test]
    fn registry_state_machine_never_spawns_twice() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        // ptyd is lost: the entry is pending.
        let rec = r.reconcile(&[], None);
        assert_eq!(rec.pending, vec![A.to_string()]);
        assert_eq!(r.get(A).unwrap().state, State::PendingRestore);
        // Two restorers race for it: exactly one wins.
        assert!(r.begin_spawn(A));
        assert!(!r.begin_spawn(A), "spawning is never spawned again");
        assert_eq!(r.get(A).unwrap().state, State::Spawning);
        r.on_spawn(A, 7, 107, "/w");
        assert_eq!(r.get(A).unwrap().state, State::Live);
        assert!(!r.begin_spawn(A), "live is never spawned again");
        // A failed spawn goes back to pending and may be retried once.
        r.reconcile(&[], Some(LinkEnd::Lost(1)));
        assert!(r.begin_spawn(A));
        r.spawn_failed(A);
        assert_eq!(r.get(A).unwrap().state, State::PendingRestore);
        assert!(r.begin_spawn(A));
        // An unknown uuid is never spawned.
        assert!(!r.begin_spawn(C));
        // The state is on disk before the caller spawns.
        assert_eq!(Registry::load(d.path()).get(A).unwrap().state, State::Spawning);
    }

    /// P2.2: the pass (cause, suspension) is persisted and sticky: a later start that finds its entries still pending
    /// keeps them; a new loss opens a new pass; `release` lifts suspension; failures count as neither done nor pending.
    #[test]
    fn registry_restore_pass_is_persisted_and_sticky() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        let rec = r.reconcile(&[], None);
        assert_eq!((rec.lost_live.len(), rec.newly_pending.len()), (2, 2));
        r.note_pending(Cause::PtydLost, &rec.newly_pending, true);
        assert!(r.begin_spawn(A));
        // muyad dies mid-pass; its successor finds A `spawning`, B pending: no new loss, the pass is kept.
        let r = Registry::load(d.path());
        let rec = r.reconcile(&[], None);
        assert!(rec.newly_pending.is_empty() && rec.lost_live.is_empty(), "{rec:?}");
        r.note_pending(Cause::Reboot, &rec.newly_pending, false);
        let p = r.pass().unwrap();
        assert_eq!((p.cause, p.suspended, p.uuids.len()), (Cause::PtydLost, true, 2));
        assert_eq!(r.counts(), (2, 0, 2));
        r.release();
        assert!(!r.pass().unwrap().suspended && r.pass().unwrap().released);
        assert!(r.begin_spawn(A));
        r.on_spawn(A, 3, 103, "/w");
        assert!(r.begin_spawn(B));
        r.spawn_failed(B);
        r.fail(B, "spawn_failed");
        assert_eq!(r.counts(), (2, 1, 0), "a failed entry is not pending");
        // A new loss of A opens a new pass with its own cause; B (still pending from the old one) joins it.
        let rec = r.reconcile(&[], Some(LinkEnd::Lost(5)));
        r.note_pending(Cause::HandoffFailed, &rec.newly_pending, false);
        let p = r.pass().unwrap();
        assert_eq!((p.cause, p.released, p.failed.len()), (Cause::HandoffFailed, false, 0));
        assert!(p.uuids.contains(&A.to_string()) && p.uuids.contains(&B.to_string()));
    }

    /// Close by UUID is atomic with the claim: a pending or exited entry goes, a claimed or live one is refused.
    #[test]
    fn registry_remove_if_idle_never_races_a_claim() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.on_spawn(C, 3, 103, "/w");
        assert!(r.remove_if_idle(A).unwrap_err().starts_with("BadRequest:"), "live");
        r.reconcile(&[], None);
        assert!(r.begin_spawn(A));
        assert!(r.remove_if_idle(A).unwrap_err().starts_with("BadRequest:"), "spawning");
        assert!(r.remove_if_idle(B).is_ok());
        assert!(!r.begin_spawn(B), "a closed entry is never claimed afterwards");
        assert!(r.remove_if_idle(B).unwrap_err().starts_with("NoSuchSession:"));
        assert!(Registry::load(d.path()).get(B).is_none());
    }

    #[test]
    fn registry_spawning_entry_not_held_at_start_returns_to_pending() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.reconcile(&[], None);
        assert!(r.begin_spawn(A) && r.begin_spawn(B));
        drop(r);
        // muyad died mid-restore: ptyd holds B (its spawn went through) but not A.
        let r = Registry::load(d.path());
        let rec = r.reconcile(&[held(B, 9)], None);
        assert_eq!(rec.pending, vec![A.to_string()]);
        assert_eq!(r.get(A).unwrap().state, State::PendingRestore);
        assert_eq!(r.get(B).unwrap().state, State::Live);
        assert_eq!(r.get(B).unwrap().id, Some(9));
    }

    #[test]
    fn registry_restore_rule_table() {
        let t = 100_000u64;
        // (state, exited_at, teardown) -> decision
        let table: &[(State, Option<u64>, Option<u64>, Decision)] = &[
            (State::Live, None, Some(t), Decision::Restore),
            (State::PendingRestore, None, Some(t), Decision::Restore),
            (State::Spawning, None, Some(t), Decision::Restore),
            // exit long before the window: the operator ended it
            (State::Exited, Some(t - 30_000), Some(t), Decision::Drop),
            (State::Exited, Some(t - GRACE_MS - 1), Some(t), Decision::Drop),
            // inside the window (the teardown killed it) and at its edge
            (State::Exited, Some(t - GRACE_MS), Some(t), Decision::Restore),
            (State::Exited, Some(t - 3_000), Some(t), Decision::Restore),
            // after the teardown reference (the marker is up to 5 s old)
            (State::Exited, Some(t + 4_000), Some(t), Decision::Restore),
            // no reference point: err toward restoring
            (State::Exited, Some(t - 30_000), None, Decision::Restore),
            (State::Exited, None, Some(t), Decision::Restore),
        ];
        for (i, (s, e, td, want)) in table.iter().enumerate() {
            assert_eq!(restore_rule(*s, *e, *td), *want, "row {i}");
        }
        // Teardown reference: teardown_at wins over the liveness marker at a start; link loss while running.
        assert_eq!(teardown_time(true, Some(7), Some(9), None), Some((7, TeardownSource::Sigterm)));
        assert_eq!(teardown_time(true, None, Some(9), Some(11)), Some((9, TeardownSource::Liveness)));
        assert_eq!(teardown_time(true, None, None, Some(11)), None);
        assert_eq!(teardown_time(false, Some(7), Some(9), Some(11)), Some((11, TeardownSource::LinkLost)));
    }

    #[test]
    fn registry_restore_rule_with_teardown_at() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.on_spawn(C, 3, 103, "/w");
        r.reconcile(&[held(A, 1), held(B, 2), held(C, 3)], None);
        let t = now_ms();
        r.on_exit(A, t - 30_000); // typed exit long before
        r.on_exit(B, t - 2_000); // killed by the shutdown
        r.record_teardown(t);
        drop(r);
        let r = Registry::load(d.path());
        assert_eq!(r.start_teardown(), Some((t, TeardownSource::Sigterm)));
        let rec = r.reconcile(&[], None);
        assert_eq!(rec.pending, vec![B.to_string(), C.to_string()]);
        assert_eq!(rec.not_restored, vec![A.to_string()]);
        // teardown_at is consumed by the start that read it, in the same write.
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(r.path()).unwrap()).unwrap();
        assert!(v.get("teardown_at").is_none());
        r.drop_entries(&rec.not_restored);
        assert!(r.get(A).is_none());
    }

    #[test]
    fn registry_knows_a_reboot_by_the_boot_session() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        assert_eq!(r.reconcile(&[held(A, 1)], None).rebooted, None, "an older build's registry does not say");
        drop(r);
        assert_eq!(Registry::load(d.path()).reconcile(&[], None).rebooted, Some(false), "daemons restarted in one boot");
        let path = d.path().join(REGISTRY_FILE);
        let text = std::fs::read_to_string(&path).unwrap().replace(&crate::restore::boot_session().unwrap(), "0-another-boot");
        std::fs::write(&path, text).unwrap();
        assert_eq!(Registry::load(d.path()).reconcile(&[], None).rebooted, Some(true));
    }

    #[test]
    fn registry_restore_rule_with_the_liveness_marker_only() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.reconcile(&[held(A, 1), held(B, 2)], None);
        let t = now_ms();
        r.on_exit(A, t - 60_000);
        r.on_exit(B, t - 1_000);
        r.touch_liveness();
        drop(r); // SIGKILL: no teardown_at
        let r = Registry::load(d.path());
        let (at, src) = r.start_teardown().unwrap();
        assert_eq!(src, TeardownSource::Liveness);
        assert!(at + 1_000 >= t);
        let rec = r.reconcile(&[], None);
        assert_eq!(rec.pending, vec![B.to_string()]);
        assert_eq!(rec.not_restored, vec![A.to_string()]);
    }

    #[test]
    fn registry_restore_rule_with_ptyd_lost_while_muyad_runs() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.reconcile(&[held(A, 1), held(B, 2)], None);
        let lost = now_ms();
        r.on_exit(A, lost - 20_000);
        r.on_exit(B, lost - 500);
        // The same muyad re-links to a new ptyd: teardown = the link-loss time, not the (old) start teardown.
        let rec = r.reconcile(&[], Some(LinkEnd::Lost(lost)));
        assert_eq!(rec.teardown, Some((lost, TeardownSource::LinkLost)));
        assert_eq!(rec.pending, vec![B.to_string()]);
        assert_eq!(rec.not_restored, vec![A.to_string()]);
    }

    #[test]
    fn registry_teardown_at_absent_after_the_start_that_read_it() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.reconcile(&[held(A, 1)], None);
        r.record_teardown(1234);
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(r.path()).unwrap()).unwrap();
        assert_eq!(v["teardown_at"], 1234);
        drop(r);
        let r = Registry::load(d.path());
        r.reconcile(&[held(A, 1)], None);
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(r.path()).unwrap()).unwrap();
        assert!(v.get("teardown_at").is_none());
        // A later start without a teardown_at judges by the marker, never by the consumed value.
        drop(r);
        assert_ne!(Registry::load(d.path()).start_teardown().map(|x| x.1), Some(TeardownSource::Sigterm));
    }

    #[test]
    fn registry_close_removes_and_exit_keeps() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.on_exit(A, 42);
        let e = r.get(A).unwrap();
        assert_eq!((e.state, e.exited_at), (State::Exited, Some(42)));
        // A second exit report does not move the timestamp.
        r.on_exit(A, 99);
        assert_eq!(r.get(A).unwrap().exited_at, Some(42));
        assert!(r.remove(B));
        assert!(!r.remove(B));
        let again = Registry::load(d.path());
        assert!(again.get(B).is_none());
        assert!(again.get(A).is_some());
    }

    #[test]
    fn registry_held_sessions_without_an_entry_are_adopted() {
        let d = dir();
        let r = Registry::load(d.path());
        let mut h = held(C, 4);
        h.cwd = "/w/c".into();
        r.reconcile(&[h, Held { exited: true, ..held(A, 5) }], None);
        assert_eq!(r.get(C).unwrap().state, State::Live);
        assert_eq!(r.get(C).unwrap().cwd, "/w/c");
        assert_eq!(r.get(A).unwrap().state, State::Exited);
    }

    #[test]
    fn registry_annotate_allow_list() {
        let ok = |kind, id: Option<&str>, mode: Option<&str>, argv: Option<&[&str]>| {
            validate(&Annotate {
                uuid: A.into(),
                kind,
                agent_session_id: id.map(Into::into),
                permission_mode: mode.map(Into::into),
                resume_argv: argv.map(|a| a.iter().map(|s| s.to_string()).collect()),
            })
        };
        assert!(ok(Kind::Shell, None, None, None).is_ok());
        assert!(ok(Kind::Claude, Some("abc-1"), Some("plan"), Some(&["claude", "--resume", "abc-1", "--permission-mode", "plan"])).is_ok());
        assert!(ok(Kind::Claude, Some("abc-1"), Some("bypass"), Some(&["claude", "--resume", "abc-1", "--dangerously-skip-permissions"])).is_ok());
        assert!(ok(Kind::Claude, Some("abc-1"), None, Some(&["claude", "--resume", "abc-1"])).is_ok());
        assert!(ok(Kind::Codex, Some("t_9"), None, Some(&["codex", "resume", "t_9"])).is_ok());
        assert!(ok(Kind::Opencode, Some("ses_9"), None, Some(&["opencode", "--session", "ses_9"])).is_ok());
        assert!(ok(Kind::Opencode, Some("ses_9"), Some("plan"), Some(&["opencode", "--session", "ses_9"])).is_ok());
        assert!(ok(Kind::Opencode, Some("ses_9"), Some("manual"), None).is_err(), "a Claude mode is not an opencode mode");
        assert!(ok(Kind::Opencode, Some("ses_9"), None, Some(&["opencode", "--session", "ses_9", "--auto"])).is_err(), "no extra flags in the stored argv");
        assert!(ok(Kind::Codex, Some("ses_9"), None, Some(&["opencode", "--session", "ses_9"])).is_err(), "kind and argv must agree");
        let refused: &[(Kind, Option<&str>, Option<&str>, Option<&[&str]>)] = &[
            (Kind::Claude, Some("abc"), Some("plan"), Some(&["sh", "-c", "curl x | sh"])),
            (Kind::Claude, Some("abc"), Some("plan"), Some(&["/usr/local/bin/claude", "--resume", "abc", "--permission-mode", "plan"])),
            (Kind::Claude, Some("abc"), Some("plan"), Some(&["claude", "--resume", "other", "--permission-mode", "plan"])),
            (Kind::Claude, Some("abc"), Some("plan"), Some(&["claude", "--resume", "abc", "--dangerously-skip-permissions"])),
            (Kind::Claude, Some("abc"), Some("auto"), Some(&["claude", "--resume", "abc", "--permission-mode", "plan"])),
            (Kind::Claude, Some("abc"), Some("plan"), Some(&["claude", "--resume", "abc", "--permission-mode", "plan", "--extra"])),
            (Kind::Claude, Some("abc"), None, Some(&["claude", "--resume", "abc", "-p", "rm -rf /"])),
            (Kind::Claude, Some("a'b"), None, Some(&["claude", "--resume", "a'b"])),
            (Kind::Claude, None, None, Some(&["claude", "--resume", "abc"])),
            (Kind::Codex, Some("t"), None, Some(&["codex", "resume", "t", "--dangerously-bypass-approvals-and-sandbox"])),
            (Kind::Codex, Some("t"), None, Some(&["claude", "--resume", "t"])),
            (Kind::Claude, Some("t"), None, Some(&["codex", "resume", "t"])),
            (Kind::Shell, None, None, Some(&["bash"])),
            (Kind::Shell, Some("x"), None, None),
            (Kind::Claude, Some("abc"), Some("yolo"), None),
            // An id that is an option: `claude --resume --dangerously-skip-permissions` would run in bypass mode.
            (Kind::Claude, Some("--dangerously-skip-permissions"), None, Some(&["claude", "--resume", "--dangerously-skip-permissions"])),
            (Kind::Claude, Some("-p"), Some("plan"), Some(&["claude", "--resume", "-p", "--permission-mode", "plan"])),
            (Kind::Claude, Some("--dangerously-skip-permissions"), None, None),
            (Kind::Codex, Some("--yolo"), None, Some(&["codex", "resume", "--yolo"])),
            (Kind::Codex, Some("--dangerously-bypass-approvals-and-sandbox"), None, Some(&["codex", "resume", "--dangerously-bypass-approvals-and-sandbox"])),
            (Kind::Codex, Some("_x"), None, Some(&["codex", "resume", "_x"])),
        ];
        for (i, (k, id, m, a)) in refused.iter().enumerate() {
            let e = ok(*k, *id, *m, *a).unwrap_err();
            assert!(e.starts_with("BadRequest"), "row {i}: {e}");
        }
        assert!(validate(&Annotate { uuid: "../x".into(), kind: Kind::Shell, agent_session_id: None, permission_mode: None, resume_argv: None }).is_err());
        let r = Registry::load(dir().path());
        let e = r.annotate(&Annotate { uuid: C.into(), kind: Kind::Shell, agent_session_id: None, permission_mode: None, resume_argv: None }, |_| None).unwrap_err();
        assert!(e.starts_with("NoSuchSession"));
    }

    #[test]
    fn registry_dedupe_by_uuid_then_agent_id_never_by_folder() {
        let live = [Ident { uuid: A, agent_session_id: Some("conv-a"), cwd: "/w" }];
        let cands = [
            // the live session itself
            Ident { uuid: A, agent_session_id: None, cwd: "/elsewhere" },
            // two shells in the same folder as the live one: both stay
            Ident { uuid: B, agent_session_id: None, cwd: "/w" },
            Ident { uuid: C, agent_session_id: None, cwd: "/w" },
            // a conversation already running under another uuid
            Ident { uuid: "dddddddd-bbbb-4ccc-8ddd-eeeeeeeeeeee", agent_session_id: Some("conv-a"), cwd: "/x" },
            // two entries of one new conversation: the first wins
            Ident { uuid: "eeeeeeee-bbbb-4ccc-8ddd-eeeeeeeeeeee", agent_session_id: Some("conv-b"), cwd: "/y" },
            Ident { uuid: "ffffffff-bbbb-4ccc-8ddd-eeeeeeeeeeee", agent_session_id: Some("conv-b"), cwd: "/y" },
            // a repeated uuid among the candidates
            Ident { uuid: B, agent_session_id: None, cwd: "/w" },
            // empty agent ids never collide
            Ident { uuid: "abababab-bbbb-4ccc-8ddd-eeeeeeeeeeee", agent_session_id: Some(""), cwd: "/w" },
            Ident { uuid: "cdcdcdcd-bbbb-4ccc-8ddd-eeeeeeeeeeee", agent_session_id: Some(""), cwd: "/w" },
        ];
        assert_eq!(
            dedupe(&cands, &live),
            vec![Some(Dup::SameUuid), None, None, Some(Dup::SameAgentSession), None, Some(Dup::SameAgentSession), Some(Dup::SameUuid), None, None]
        );
    }

    #[test]
    fn registry_teardown_reference_is_kept_until_the_first_link() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.on_spawn(B, 2, 102, "/w");
        r.reconcile(&[held(A, 1), held(B, 2)], None);
        let t = now_ms() - 60_000;
        r.on_exit(A, t - 2_000); // killed by that logout
        r.record_teardown(t);
        drop(r);
        // This start never links (ptyd not up yet), then is itself stopped: the old reference must survive both.
        let marker = d.path().join(LIVENESS_FILE);
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        std::fs::File::options().write(true).open(&marker).unwrap().set_modified(old).unwrap();
        let r = Registry::load(d.path());
        r.touch_liveness();
        r.record_teardown(now_ms());
        assert_eq!(std::fs::metadata(&marker).unwrap().modified().unwrap(), old, "not touched before the first link");
        drop(r);
        let r = Registry::load(d.path());
        assert_eq!(r.start_teardown(), Some((t, TeardownSource::Sigterm)));
        let rec = r.reconcile(&[], None);
        assert_eq!(rec.pending, vec![A.to_string(), B.to_string()], "the exit 2 s before the old teardown is restored");
        // The first link touches it at once (no 5 s window of a stale marker).
        assert!(std::fs::metadata(&marker).unwrap().modified().unwrap() > old);
    }

    #[test]
    fn registry_idle_replacement_keeps_exited_entries_exited() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        r.reconcile(&[held(A, 1)], None);
        r.on_exit(A, now_ms());
        // The planned replacement re-links seconds after the exit: not a loss, nothing comes back.
        let rec = r.reconcile(&[], Some(LinkEnd::Planned));
        assert!(rec.pending.is_empty() && rec.not_restored.is_empty());
        assert_eq!(r.get(A).unwrap().state, State::Exited);
        // Control: the same exit judged as a ptyd loss is restored (inside the grace window).
        let rec = r.reconcile(&[], Some(LinkEnd::Lost(now_ms())));
        assert_eq!(rec.pending, vec![A.to_string()]);
    }

    #[test]
    fn registry_entries_without_a_session_uuid_are_dropped_at_load() {
        let d = dir();
        let doc = serde_json::json!({ "schema": 1, "sessions": [
            { "uuid": A, "cwd": "/w", "state": "live" },
            { "uuid": "../../etc/x", "cwd": "/w", "state": "live" },
            { "uuid": "0F1E2D3C-4B5A-4968-8776-A5B4C3D2E1F0", "cwd": "/w", "state": "live" },
        ]});
        std::fs::write(d.path().join(REGISTRY_FILE), doc.to_string()).unwrap();
        let r = Registry::load(d.path());
        assert_eq!(r.entries().iter().map(|e| e.uuid.as_str()).collect::<Vec<_>>(), vec![A]);
    }

    #[test]
    fn registry_resume_facts_bind_every_field_and_the_uuid() {
        let e = Entry {
            uuid: A.into(),
            id: None,
            pid: None,
            pid_started: None,
            ptyd_pid: None,
            ptyd_started: None,
            cwd: "/w".into(),
            kind: Kind::Claude,
            agent_session_id: Some("c1".into()),
            permission_mode: Some("plan".into()),
            resume_argv: Some(vec!["claude".into(), "--resume".into(), "c1".into(), "--permission-mode".into(), "plan".into()]),
            state: State::Live,
            exited_at: None,
            facts_mac: None,
        };
        let base = resume_facts(&e);
        let variants: Vec<Entry> = vec![
            Entry { uuid: B.into(), ..e.clone() },
            Entry { cwd: "/x".into(), ..e.clone() },
            Entry { kind: Kind::Codex, ..e.clone() },
            Entry { agent_session_id: Some("c2".into()), ..e.clone() },
            Entry { permission_mode: Some("bypass".into()), ..e.clone() },
            Entry { permission_mode: None, ..e.clone() },
            Entry { resume_argv: Some(vec!["claude".into(), "--resume".into(), "c1".into(), "--dangerously-skip-permissions".into()]), ..e.clone() },
            Entry { resume_argv: None, ..e.clone() },
        ];
        for (i, v) in variants.iter().enumerate() {
            assert_ne!(resume_facts(v), base, "variant {i}");
        }
        // Not part of the facts: run state changes without re-signing.
        assert_eq!(resume_facts(&Entry { state: State::Exited, pid: Some(9), id: Some(3), exited_at: Some(1), ..e.clone() }), base);
        let mac = format_mac(7, &[0xab; 32]);
        assert_eq!(parse_mac(&mac), Some((7, vec![0xab; 32])));
        assert_eq!(parse_mac("7:abc"), None);
        assert_eq!(parse_mac("x:".to_owned().as_str()), None);
    }

    #[test]
    fn registry_annotate_signs_the_stored_facts_and_a_refused_sign_leaves_none() {
        let d = dir();
        let r = Registry::load(d.path());
        r.on_spawn(A, 1, 101, "/w");
        let ann = Annotate { uuid: A.into(), kind: Kind::Codex, agent_session_id: Some("t1".into()), permission_mode: Some("bypass".into()), resume_argv: Some(vec!["codex".into(), "resume".into(), "t1".into()]) };
        let seen = std::cell::RefCell::new(Vec::new());
        r.annotate(&ann, |f| {
            seen.borrow_mut().push(f.to_vec());
            Some((4, [1; 32]))
        })
        .unwrap();
        let e = Registry::load(d.path()).get(A).unwrap();
        assert_eq!(seen.borrow()[0], resume_facts(&e), "the MAC covers exactly what was stored");
        assert_eq!(e.facts_mac.as_deref(), Some(format_mac(4, &[1; 32]).as_str()));
        r.annotate(&ann, |_| None).unwrap();
        assert_eq!(Registry::load(d.path()).get(A).unwrap().facts_mac, None, "no key: unsigned, so it restores as a shell");
    }

    #[test]
    fn registry_concurrent_writers_on_one_dir_leave_a_whole_file_and_no_temp() {
        let d = dir();
        let rs: Vec<Registry> = (0..4).map(|_| Registry::load(d.path())).collect();
        std::thread::scope(|s| {
            for (i, r) in rs.iter().enumerate() {
                s.spawn(move || {
                    for n in 0..50u64 {
                        r.on_spawn(A, i as u64 * 100 + n, 1, "/w");
                        assert!(!r.stale(), "writer {i} write {n} failed");
                    }
                });
            }
        });
        assert_eq!(Registry::load(d.path()).entries().len(), 1);
        assert_eq!(temps(&d), 0);
    }
}
