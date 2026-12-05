//! Claude Code session reader. Shells out to `claude agents --json` (the stable,
//! machine-readable source per the PRD) and maps the result onto the frontend's
//! `AgentSession` contract. Fields not exposed by the CLI (token usage, quota,
//! active task/file) are left empty for now — they come from transcript parsing
//! in a later phase.

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

/// Raw entry as emitted by `claude agents --json`. Only the fields we rely on are
/// declared; unknown/extra fields are ignored (schema is version-volatile).
#[derive(Debug, Deserialize)]
struct RawAgent {
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    pid: Option<i64>,
    /// Short background-session id (present only for `kind == "background"`); this is
    /// what `claude attach/stop/logs/respawn <id>` expect.
    id: Option<String>,
    /// Human label for background sessions.
    name: Option<String>,
    cwd: Option<String>,
    kind: Option<String>,
    #[serde(rename = "startedAt")]
    started_at: Option<i64>,
    /// interactive sessions: "idle" | "busy"; background: "working" | "blocked" | ...
    status: Option<String>,
    state: Option<String>,
    /// Present when this session was spawned by another Claude session (sub-agent).
    #[serde(rename = "parentSessionId", default)]
    parent_session_id: Option<String>,
    /// Present when `status`/`state` is a waiting kind — the reason, e.g. "permission
    /// prompt". Absent for working/idle/stopped sessions.
    #[serde(rename = "waitingFor", default)]
    waiting_for: Option<String>,
}

pub use crate::broker::AgentSession;

/// Resolve the `claude` binary once per process. The path never changes during a
/// run, but `list_agent_sessions` is polled on a timer — without caching, every
/// refresh spawned a throwaway `claude --version` (~38 ms + a full Node startup)
/// just to re-confirm the same path. `OnceLock` collapses that to a single probe.
pub fn claude_bin() -> &'static str {
    static BIN: OnceLock<String> = OnceLock::new();
    BIN.get_or_init(resolve_claude_bin).as_str()
}

/// GUI apps on macOS inherit a minimal PATH (`/usr/bin:/bin:/usr/sbin:/sbin`) that
/// excludes every common `claude` install location, so a bare `claude` fails when
/// Muya is launched from Finder/Dock rather than a terminal.
///
/// Resolution order — the shell probe is what makes this work for OTHER people's
/// machines, not just ours: a hardcoded candidate list only covers install layouts
/// we happened to think of, and silently fails for anyone using a Node version
/// manager (nvm/fnm/volta), a custom prefix, or any other setup. Asking the user's
/// OWN login shell resolves whatever *they* actually configured.
fn resolve_claude_bin() -> String {
    let candidates = claude_candidates();
    // First candidate that can actually answer `agents --json` wins.
    for c in &candidates {
        if supports_agents_json(c) {
            return c.clone();
        }
    }
    // Nothing works — return the first one that at least exists so the caller's
    // error message names a real path, else a bare "claude" for a clean not-found.
    candidates
        .into_iter()
        .find(|c| c != "claude" && std::path::Path::new(c).is_file())
        .unwrap_or_else(|| "claude".to_string())
}

/// The first `claude` that accepts `probe` (e.g. `["plugin", "--help"]`) with exit 0. Same
/// candidate order as `claude_bin`, but for a capability other than `agents --json` — the
/// plugin commands need a CLI that has them, whichever one `agents` picked. Not cached (rare,
/// operator-triggered calls).
pub fn claude_bin_supporting(probe: &[&str]) -> Option<String> {
    claude_candidates().into_iter().find(|c| {
        Command::new(c)
            .args(probe)
            .stdin(std::process::Stdio::null())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

fn claude_candidates() -> Vec<String> {
    // Candidates in preference order. EXISTING is not good enough — each is probed
    // for the capability we actually need (see `supports_agents_json`).
    let mut candidates: Vec<String> = vec!["claude".to_string()];
    if let Some(path) = claude_via_login_shell() {
        candidates.push(path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        for rel in [".local/bin/claude", ".local/share/claude/bin/claude"] {
            candidates.push(
                std::path::Path::new(&home)
                    .join(rel)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    candidates.push("/opt/homebrew/bin/claude".to_string());
    candidates.push("/usr/local/bin/claude".to_string());
    candidates
}

/// Does this `claude` actually support `agents --json`, the one call Muya's whole
/// session layer is built on?
///
/// Existence and `--version` are NOT sufficient tests. Real incident (v0.2.41):
/// this machine had a stale Homebrew `claude` 2.1.78 earlier on PATH than the
/// current 2.1.245 in `~/.local/bin`. The old binary exists, runs, and answers
/// `--version` happily — but rejects `--json` outright ("unknown option"), so
/// `list_agent_sessions` returned nothing: Claude sessions lost their ✨ icon and
/// the Sessions tab went empty. Probing the capability, not the path, is what
/// prevents silently binding to a too-old CLI.
fn supports_agents_json(bin: &str) -> bool {
    let Ok(out) = Command::new(bin).args(["agents", "--json"]).output() else {
        return false;
    };
    out.status.success() && serde_json::from_slice::<serde_json::Value>(&out.stdout).is_ok()
}

/// Ask the operator's login shell where `claude` is. Returns an absolute path only
/// when the shell resolved it to a file that actually exists — a shell function or
/// alias (which `command -v` may echo back as a non-path) is rejected, since we need
/// something `Command::new` can execute.
fn claude_via_login_shell() -> Option<String> {
    bin_via_login_shell("claude")
}

/// Ask the operator's login shell where `name` is, for any agent CLI.
///
/// Shared by every CLI Muya can launch: a hardcoded candidate list only covers
/// install layouts we happened to think of and silently fails for anyone using a
/// version manager or custom prefix. The user's own login shell knows what they
/// actually configured — that is what makes resolution work on OTHER people's
/// machines, which is the whole point (Golden Rule §9).
pub fn bin_via_login_shell(name: &str) -> Option<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())?;
    let out = Command::new(&shell)
        .args(["-l", "-c", "command -v \"$1\"", "muya-which", name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() || !std::path::Path::new(&path).is_file() {
        return None;
    }
    Some(path)
}

/// Best-effort current branch for a working directory; "—" if not a git repo.
///
/// Memoized by cwd with a short TTL: a single Sessions refresh maps many sessions,
/// and parallel agents commonly share one repo — without the cache each of the N
/// sessions spawned its own `git rev-parse` (~6 ms apiece) every refresh. The 15 s
/// TTL keeps within-refresh calls (and rapid manual refreshes) on the cache while
/// still reflecting a real branch switch on the next cycle.
fn branch_for(cwd: &str) -> String {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    const TTL: std::time::Duration = std::time::Duration::from_secs(15);

    if let Ok(map) = cache.lock() {
        if let Some((branch, at)) = map.get(cwd) {
            if at.elapsed() < TTL {
                return branch.clone();
            }
        }
    }

    let branch = resolve_branch(cwd);
    if let Ok(mut map) = cache.lock() {
        // Every cwd ever seen used to stay forever; drop expired entries as it grows.
        if map.len() >= 64 {
            map.retain(|_, (_, at)| at.elapsed() < TTL);
        }
        map.insert(cwd.to_string(), (branch.clone(), Instant::now()));
    }
    branch
}

/// Uncached `git rev-parse` for a working directory; "—" if not a git repo.
fn resolve_branch(cwd: &str) -> String {
    Command::new("git")
        .args(["-C", cwd, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "—".to_string())
}

/// Map the CLI status onto the 4 frontend states.
fn map_status(raw: &RawAgent) -> String {
    let s = raw
        .state
        .as_deref()
        .or(raw.status.as_deref())
        .unwrap_or("")
        .to_lowercase();
    match s.as_str() {
        "busy" | "working" => "working",
        "blocked" | "waiting" => "waiting-for-input",
        "idle" | "done" => "idle",
        "stopped" | "failed" => "stopped",
        _ => "idle",
    }
    .to_string()
}

fn name_from_cwd(cwd: &str, fallback: &str) -> String {
    std::path::Path::new(cwd)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_string())
}

/// Human duration since `started_at` (ms epoch), e.g. "12m" / "1h 4m".
fn duration_since(started_at: Option<i64>) -> String {
    let Some(start_ms) = started_at else {
        return "—".to_string();
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(start_ms);
    let secs = ((now_ms - start_ms).max(0)) / 1000;
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

fn map_agent(raw: RawAgent) -> AgentSession {
    let id = raw.session_id.clone().unwrap_or_default();
    let cwd = raw.cwd.clone().unwrap_or_default();
    let short = id.split('-').next().unwrap_or(&id).to_string();
    // Background sessions are the ones `claude attach <id>` accepts. They carry a
    // short `id` (and a `state`); interactive sessions don't.
    let attachable = raw.kind.as_deref() == Some("background") || raw.id.is_some();
    let attach_id = raw.id.clone().unwrap_or_else(|| id.clone());
    // Prefer the session's own name; fall back to the directory, then the short id.
    let name = raw
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| name_from_cwd(&cwd, &short));
    AgentSession {
        name,
        branch: if cwd.is_empty() {
            "—".to_string()
        } else {
            branch_for(&cwd)
        },
        status: map_status(&raw),
        duration: duration_since(raw.started_at),
        created_at: raw.started_at.map(|t| t.to_string()).unwrap_or_default(),
        worktree: cwd,
        id,
        active_task: String::new(),
        active_file: String::new(),
        tokens_used: 0,
        models_used: raw.kind.unwrap_or_default(),
        quota_burn: 0.0,
        attachable,
        attach_id,
        pid: raw.pid,
        parent_id: raw.parent_session_id,
        waiting_for: raw.waiting_for,
        agent: "claude".to_string(),
    }
}

/// Map an opencode session into the same row shape as a Claude one.
///
/// Most fields are simply not available from `opencode session list`: there is no
/// pid, no parent, no working/waiting state, no cwd. They are left empty rather
/// than invented — a fabricated "idle" would be indistinguishable from a real one
/// and would make the status column lie.
fn map_opencode(s: crate::opencode::OpencodeSession) -> AgentSession {
    let short = s.id.split('_').next_back().unwrap_or(&s.id).to_string();
    let name = if s.title.trim().is_empty() {
        short
    } else {
        s.title.clone()
    };
    let cwd = s.directory.clone();
    AgentSession {
        name,
        // A real directory means a real branch, exactly as for a Claude row.
        branch: if cwd.is_empty() {
            "—".to_string()
        } else {
            branch_for(&cwd)
        },
        // opencode reports no live state, so claiming one would be a lie. "idle"
        // is the honest floor: the row exists and can be resumed.
        status: "idle".to_string(),
        duration: String::new(),
        created_at: s.created_at,
        worktree: cwd,
        attach_id: s.id.clone(),
        id: s.id,
        active_task: String::new(),
        active_file: String::new(),
        tokens_used: 0,
        models_used: String::new(),
        quota_burn: 0.0,
        // Not attachable in the `claude attach` sense — opencode resumes with
        // `--session <id>`, which the frontend builds from `agent` + `id`.
        attachable: false,
        pid: None,
        parent_id: None,
        waiting_for: None,
        agent: "opencode".to_string(),
    }
}

/// `claude agents --json --all` can list one conversation twice (its live process and its stored
/// record, with different states). One session id is one row: the one with a live process wins, then
/// the one that is not stopped, then the first (they come newest first). Rows without an id stay.
fn dedupe_by_session_id(sessions: &mut Vec<AgentSession>) {
    let rank = |s: &AgentSession| (s.pid.is_some(), s.status != "stopped");
    let mut best: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, s) in sessions.iter().enumerate() {
        if s.id.is_empty() {
            continue;
        }
        match best.get(&s.id) {
            Some(&j) if rank(&sessions[j]) >= rank(s) => {}
            _ => {
                best.insert(s.id.clone(), i);
            }
        }
    }
    let mut i = 0;
    sessions.retain(|s| {
        let keep = s.id.is_empty() || best.get(&s.id) == Some(&i);
        i += 1;
        keep
    });
}

/// Append a short discriminator to names that collide, so every parallel session is
/// visually distinguishable (the whole point of the control plane).
fn disambiguate_names(sessions: &mut [AgentSession]) {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for s in sessions.iter() {
        *counts.entry(s.name.clone()).or_default() += 1;
    }
    for s in sessions.iter_mut() {
        if counts.get(&s.name).copied().unwrap_or(0) > 1 {
            let hint = if !s.attach_id.is_empty() && s.attach_id != s.id {
                s.attach_id.clone()
            } else {
                s.id.split('-').next().unwrap_or(&s.id).to_string()
            };
            s.name = format!("{} ({})", s.name, hint);
        }
    }
}

/// Oldest Claude Code Muya starts with `--dangerously-load-development-channels`
/// (PRD `bridge-channel-delivery`). The docs give no minimum for channels; 2.1.234 is
/// the release they name for the per-session channel opt-in, so anything at or above
/// it has the flag. An older CLI would reject the unknown option and the session
/// would not start — and `--version` cannot be used to probe it (it ignores other
/// flags), hence a version check.
const CHANNELS_MIN_VERSION: (u64, u64, u64) = (2, 1, 234);

/// `"2.1.292 (Claude Code)"` → `(2, 1, 292)`.
fn parse_cli_version(out: &str) -> Option<(u64, u64, u64)> {
    let v = out.split_whitespace().next()?;
    let mut it = v.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// Tauri command: may Muya launch Claude with its channel flag? False when the CLI
/// is missing, unparseable, or older than `CHANNELS_MIN_VERSION` — messages to such
/// sessions are then typed into their terminal instead.
pub fn claude_channels_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        Command::new(claude_bin())
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| parse_cli_version(&String::from_utf8_lossy(&o.stdout)))
            .is_some_and(|v| v >= CHANNELS_MIN_VERSION)
    })
}

/// The `claude` Launch should type: an absolute path that passed the capability probe (`agents --json`),
/// or None when this Mac has no usable Claude Code. Cached on success only, so installing it later works.
pub fn claude_usable() -> Option<String> {
    static OK: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    let slot = OK.get_or_init(|| Mutex::new(None));
    if let Some(p) = slot.lock().ok().and_then(|g| g.clone()) {
        return Some(p);
    }
    let found = claude_candidates().into_iter().find(|c| supports_agents_json(c))?;
    let abs = if found.contains('/') { found } else { bin_via_login_shell(&found).unwrap_or(found) };
    if let Ok(mut g) = slot.lock() {
        *g = Some(abs.clone());
    }
    Some(abs)
}

/// Tauri command: live Claude Code sessions from `claude agents --json`.
/// `--all` includes completed sessions too.
pub async fn list_agent_sessions(include_all: Option<bool>) -> Result<Vec<AgentSession>, String> {
    // `claude agents --json` is a Node subprocess (~hundreds of ms) plus per-session
    // git lookups. Run it on the blocking pool so it never occupies a tokio WORKER
    // thread — polled every few seconds, a worker-bound subprocess starved the shared
    // pool and stalled fast fs commands (list_dir/read_file) for ~10s (L31).
    tokio::task::spawn_blocking(move || list_agent_sessions_sync(include_all))
        .await
        .map_err(|e| format!("agents task join failed: {e}"))?
}

/// How long one `claude agents --json` answer is reused. The UI list, the per-tab
/// session probe and the MCP broker all ask within seconds of each other; each call
/// is a Node start (~0.25 s CPU), which was most of Muya's idle CPU.
const AGENTS_TTL: std::time::Duration = std::time::Duration::from_secs(5);

/// Cached answers, `[live, all]`. The lock is held while a fetch runs, so callers
/// arriving together wait for that one subprocess instead of starting their own.
/// Errors are not cached.
static AGENTS_CACHE: Mutex<[Option<(Instant, Vec<AgentSession>)>; 2]> = Mutex::new([None, None]);

pub fn list_agent_sessions_sync(include_all: Option<bool>) -> Result<Vec<AgentSession>, String> {
    let slot = usize::from(include_all.unwrap_or(false));
    let mut cache = AGENTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = &cache[slot] {
        if at.elapsed() < AGENTS_TTL {
            return Ok(list.clone());
        }
    }
    let list = fetch_agent_sessions(include_all)?;
    cache[slot] = Some((Instant::now(), list.clone()));
    Ok(list)
}

/// Like `list_agent_sessions_sync`, but always asks `claude` and refreshes the cache.
/// For MCP tools (send/close/list session): a session opened a second ago must be found.
pub fn list_agent_sessions_fresh(include_all: Option<bool>) -> Result<Vec<AgentSession>, String> {
    let slot = usize::from(include_all.unwrap_or(false));
    let mut cache = AGENTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let list = fetch_agent_sessions(include_all)?;
    cache[slot] = Some((Instant::now(), list.clone()));
    Ok(list)
}

fn fetch_agent_sessions(include_all: Option<bool>) -> Result<Vec<AgentSession>, String> {
    let claude = fetch_claude_sessions(include_all);
    let include_codex = include_all.unwrap_or(false);
    let mut other = if include_codex { crate::codex::list_sessions() } else { Vec::new() };
    other.extend(crate::opencode::list_sessions().into_iter().map(map_opencode));
    let mut sessions = match claude {
        Ok(rows) => rows,
        Err(_) if !other.is_empty() || crate::codex::usable().is_some() => Vec::new(),
        Err(error) => return Err(error),
    };
    sessions.extend(other);
    dedupe_by_session_id(&mut sessions);
    disambiguate_names(&mut sessions);
    sort_newest_first(&mut sessions);
    Ok(sessions)
}

fn fetch_claude_sessions(include_all: Option<bool>) -> Result<Vec<AgentSession>, String> {
    let mut cmd = Command::new(claude_bin());
    cmd.args(["agents", "--json"]);
    if include_all.unwrap_or(false) {
        cmd.arg("--all");
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to run `claude agents --json`: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`claude agents --json` exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let raw: Vec<RawAgent> = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("failed to parse claude agents JSON: {e}"))?;
    Ok(raw.into_iter().map(map_agent).collect())
}



/// Order sessions most-recently-started first. `created_at` holds the start time
/// as a millisecond-epoch string (empty when the CLI didn't report one); entries
/// without a timestamp sort last so live, dated sessions stay on top.
fn sort_newest_first(sessions: &mut [AgentSession]) {
    sessions.sort_by(|a, b| {
        let ka = a.created_at.parse::<i64>().ok();
        let kb = b.created_at.parse::<i64>().ok();
        match (ka, kb) {
            (Some(x), Some(y)) => y.cmp(&x), // newest first
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
}

/// Stop any session: background → `claude stop <id>`; interactive (no background id)
/// → terminate the OS process by pid.
pub fn kill_session(id: Option<String>, pid: Option<i64>) -> Result<String, String> {
    if let Some(id) = id.filter(|s| !s.is_empty()) {
        return stop_agent(id);
    }
    let pid = pid.ok_or("no background id and no pid to kill")?;
    let output = Command::new("kill")
        .arg(pid.to_string())
        .output()
        .map_err(|e| format!("failed to run kill: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "kill {pid} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(format!("sent SIGTERM to pid {pid}"))
}

/// Stop a background session: `claude stop <id>`.
pub fn stop_agent(id: String) -> Result<String, String> {
    let output = Command::new(claude_bin())
        .args(["stop", &id])
        .output()
        .map_err(|e| format!("failed to run `claude stop`: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`claude stop {id}` failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_rows_are_tagged_and_never_invent_a_status() {
        let row = map_opencode(crate::opencode::OpencodeSession {
            id: "ses_abc123".into(),
            title: "refactor auth".into(),
            created_at: "1750000000000".into(),
            directory: String::new(),
        });
        // The row must say which CLI it came from — every action on it (resume,
        // stop) spells its flags differently per agent.
        assert_eq!(row.agent, "opencode");
        assert_eq!(row.name, "refactor auth");
        assert_eq!(row.id, "ses_abc123");
        // `opencode session list` reports no pid, parent or live state. Leaving them
        // empty is the point: a fabricated value would be indistinguishable from a
        // real one and would make the status column lie.
        assert_eq!(row.pid, None);
        assert_eq!(row.parent_id, None);
        assert_eq!(row.waiting_for, None);
        assert!(
            !row.attachable,
            "opencode resumes with --session, not claude attach"
        );
    }

    #[test]
    fn an_untitled_opencode_session_still_gets_a_usable_name() {
        let row = map_opencode(crate::opencode::OpencodeSession {
            id: "ses_xyz".into(),
            title: String::new(),
            created_at: String::new(),
            directory: String::new(),
        });
        assert_eq!(row.name, "xyz", "a nameless row is unusable in a list");
    }

    fn session(id: &str, name: &str) -> AgentSession {
        AgentSession {
            agent: "claude".into(),
            id: id.into(),
            name: name.into(),
            branch: "—".into(),
            worktree: String::new(),
            status: "idle".into(),
            active_task: String::new(),
            active_file: String::new(),
            tokens_used: 0,
            models_used: String::new(),
            quota_burn: 0.0,
            duration: String::new(),
            created_at: String::new(),
            attachable: false,
            attach_id: String::new(),
            pid: None,
            parent_id: None,
            waiting_for: None,
        }
    }

    #[test]
    fn sort_newest_first_orders_by_start_time_desc() {
        let mut older = session("a", "older");
        older.created_at = "1000".into();
        let mut newer = session("b", "newer");
        newer.created_at = "5000".into();
        let undated = session("c", "undated"); // created_at stays ""

        let mut list = vec![older, undated, newer];
        sort_newest_first(&mut list);

        let order: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            order,
            vec!["newer", "older", "undated"],
            "newest first; undated entries sink to the bottom"
        );
    }

    #[test]
    fn map_status_maps_states() {
        let mut r = RawAgent {
            session_id: None,
            pid: None,
            id: None,
            name: None,
            cwd: None,
            kind: None,
            started_at: None,
            status: Some("busy".into()),
            state: None,
            parent_session_id: None,
            waiting_for: None,
        };
        assert_eq!(map_status(&r), "working");
        r.state = Some("blocked".into());
        assert_eq!(map_status(&r), "waiting-for-input"); // state wins over status
        r.state = Some("done".into());
        assert_eq!(map_status(&r), "idle");
    }

    fn raw(id: &str, name: &str, pid: Option<i64>, status: &str) -> AgentSession {
        map_agent(RawAgent {
            session_id: Some(id.into()),
            pid,
            id: None,
            name: Some(name.into()),
            cwd: None,
            kind: None,
            started_at: None,
            status: Some(status.into()),
            state: None,
            parent_session_id: None,
            waiting_for: None,
        })
    }

    #[test]
    fn one_session_id_is_one_row_the_live_one() {
        let mut v = vec![
            raw("a", "same", None, "stopped"),
            raw("b", "other", Some(5), "idle"),
            raw("a", "same", Some(9), "working"),
        ];
        dedupe_by_session_id(&mut v);
        assert_eq!(v.len(), 2);
        let a = v.iter().find(|s| s.id == "a").unwrap();
        assert_eq!((a.pid, a.status.as_str()), (Some(9), "working"));
        // and the duplicate no longer makes the name look ambiguous
        disambiguate_names(&mut v);
        assert_eq!(v.iter().find(|s| s.id == "a").unwrap().name, "same");
    }

    #[test]
    fn map_agent_threads_waiting_for_through() {
        let r = RawAgent {
            session_id: Some("id1".into()),
            pid: None,
            id: None,
            name: Some("blocked-one".into()),
            cwd: None,
            kind: None,
            started_at: None,
            status: Some("waiting".into()),
            state: None,
            parent_session_id: None,
            waiting_for: Some("permission prompt".into()),
        };
        let mapped = map_agent(r);
        assert_eq!(mapped.status, "waiting-for-input");
        assert_eq!(mapped.waiting_for.as_deref(), Some("permission prompt"));

        let r2 = RawAgent {
            session_id: Some("id2".into()),
            pid: None,
            id: None,
            name: Some("idle-one".into()),
            cwd: None,
            kind: None,
            started_at: None,
            status: Some("idle".into()),
            state: None,
            parent_session_id: None,
            waiting_for: None,
        };
        assert_eq!(map_agent(r2).waiting_for, None);
    }

    #[test]
    fn disambiguate_appends_id_only_on_collision() {
        let mut s = vec![
            session("aaaa-1", "proj"),
            session("bbbb-2", "proj"),
            session("cccc-3", "unique"),
        ];
        disambiguate_names(&mut s);
        assert_eq!(s[0].name, "proj (aaaa)");
        assert_eq!(s[1].name, "proj (bbbb)");
        assert_eq!(s[2].name, "unique"); // no collision → untouched
    }

    /// Live: a second ask within the TTL is served from the cache — no second `claude` start.
    #[test]
    #[ignore = "machine-specific: needs live claude CLI"]
    fn live_second_call_within_ttl_is_cached() {
        let t0 = Instant::now();
        let first = list_agent_sessions_sync(Some(true)).expect("first call");
        let cold = t0.elapsed();
        let t1 = Instant::now();
        let second = list_agent_sessions_sync(Some(true)).expect("second call");
        let warm = t1.elapsed();
        println!("cold {cold:?}, warm {warm:?}");
        assert_eq!(first.len(), second.len());
        assert!(
            warm < std::time::Duration::from_millis(5),
            "warm call took {warm:?}"
        );
        let t2 = Instant::now();
        list_agent_sessions_fresh(Some(true)).expect("fresh call");
        assert!(t2.elapsed() > warm, "fresh call must ask claude again");
    }

    /// Live smoke test against the local `claude` install — prints mapped sessions.
    #[test]
    #[ignore = "machine-specific: needs live claude CLI"]
    fn live_sessions_smoke() {
        match list_agent_sessions_sync(Some(false)) {
            Ok(sessions) => {
                println!("mapped {} session(s):", sessions.len());
                for s in &sessions {
                    println!(
                        "  id={} name={} branch={} status={} worktree={} dur={}",
                        &s.id[..s.id.len().min(8)],
                        s.name,
                        s.branch,
                        s.status,
                        s.worktree,
                        s.duration
                    );
                }
            }
            Err(e) => println!("list_agent_sessions errored (claude may be unavailable): {e}"),
        }
    }

    #[test]
    fn cli_version_parses_and_gates_channels() {
        assert_eq!(
            parse_cli_version("2.1.292 (Claude Code)"),
            Some((2, 1, 292))
        );
        assert_eq!(parse_cli_version("2.1.234"), Some((2, 1, 234)));
        assert_eq!(parse_cli_version("garbage"), None);
        assert_eq!(parse_cli_version(""), None);
        assert!(parse_cli_version("2.1.234").unwrap() >= CHANNELS_MIN_VERSION);
        assert!(parse_cli_version("2.1.233").unwrap() < CHANNELS_MIN_VERSION);
        assert!(parse_cli_version("2.2.0").unwrap() >= CHANNELS_MIN_VERSION);
    }

    #[test]
    fn claude_bin_is_resolved_once_and_stable() {
        // Cached resolver must return the same path on every call (no re-probe).
        let a = claude_bin();
        let b = claude_bin();
        assert_eq!(a, b, "claude_bin should be stable across calls");
        assert!(
            !a.is_empty(),
            "claude_bin should resolve to a non-empty path"
        );
    }

    #[test]
    fn branch_for_is_memoized_within_ttl() {
        // The repo root (src-tauri/..) is a git repo in this checkout.
        let cwd = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

        // The cached hit must be far cheaper than a real git spawn (proves no re-spawn per call). Relative, not
        // absolute: a loaded machine slows both, so the ratio stays meaningful where "< 1 ms" flaked.
        let t = Instant::now();
        let spawned = resolve_branch(cwd);
        let spawn_elapsed = t.elapsed();
        let first = branch_for(cwd); // warms the cache
        let t = Instant::now();
        let second = branch_for(cwd);
        let cached_elapsed = t.elapsed();

        assert_eq!(first, second, "cached branch must match the resolved one");
        assert_eq!(second, spawned, "cache must return the same value the uncached path would");
        assert!(
            cached_elapsed * 5 < spawn_elapsed,
            "cached branch lookup should skip the git spawn (cached {cached_elapsed:?} vs spawn {spawn_elapsed:?})"
        );
    }
}
