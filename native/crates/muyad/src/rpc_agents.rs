//! P2 Rpc methods: agent control (`agents.*`), operator-pinned operations (`agent_ops.*`), the
//! header CPU/RAM readout (`metrics.get`) and `vault.lock` (the `muya://vault-locked` event).
//! Same behaviour as the Tauri commands of the same names; the app is the only caller (the agents'
//! own broker socket has no path here, so `agent_ops.upsert` stays operator-only).

use crate::Muyad;
use muya_core::agent_setup::{before_start, Client};
use muya_core::{agent_files, agent_ops, agents, metrics};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Executable name of the PTY daemon — counted in the readout next to muyad and the sessions.
const PTYD_NAME: &str = "muya-ptyd";
/// How long a ptyd lookup (a scan of the process table) is reused.
const PTYD_RESCAN: Duration = Duration::from_secs(30);

/// State of `metrics.get`: the persistent sampler (CPU% needs two polls) and the cached ptyd pids.
#[derive(Default)]
pub struct MetricsState {
    sampler: metrics::Metrics,
    ptyd: Mutex<Option<(Instant, Vec<u32>)>>,
}

impl MetricsState {
    fn ptyd_pids(&self) -> Vec<u32> {
        let Ok(mut cache) = self.ptyd.lock() else {
            return Vec::new();
        };
        let stale = cache
            .as_ref()
            .is_none_or(|(at, pids)| pids.is_empty() || at.elapsed() > PTYD_RESCAN);
        if stale {
            *cache = Some((
                Instant::now(),
                metrics::pids_named(&self.sampler, PTYD_NAME),
            ));
        }
        cache.as_ref().map(|(_, p)| p.clone()).unwrap_or_default()
    }

    /// `{cpu, memMb, processes:[{name,pid,cpu,memMb}]}` — muyad itself, ptyd and every live session's
    /// shell. `cpu`/`memMb` are the sums, so the header shows one number like the Tauri readout.
    pub fn get(&self, session_pids: &[i32]) -> Value {
        let ptyd = self.ptyd_pids();
        let mut procs: Vec<(String, u32)> = vec![("muyad".into(), std::process::id())];
        // A session's shell is `muya-ptyd --exec-with-ctty` for a moment before it execs into the shell, so
        // a ptyd scan landing in that window caches the session pid as a daemon (and keeps it 30 s). Sessions win.
        procs.extend(
            ptyd.iter()
                .filter(|p| !session_pids.contains(&(**p as i32)))
                .map(|p| (PTYD_NAME.to_string(), *p)),
        );
        procs.extend(
            session_pids
                .iter()
                .filter(|p| **p > 1)
                .map(|p| ("session".to_string(), *p as u32)),
        );
        let refs: Vec<(&str, u32)> = procs.iter().map(|(n, p)| (n.as_str(), *p)).collect();
        let (total, rows) = metrics::sample_many(&self.sampler, &refs);
        json!({ "cpu": total.cpu, "memMb": total.mem_mb, "processes": rows })
    }
}

#[derive(Deserialize)]
struct StopParams {
    id: String,
}

#[derive(Deserialize)]
struct KillParams {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    pid: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TouchedParams {
    cwd: String,
    session_id: String,
}

#[derive(Deserialize)]
struct OpParams {
    op: agent_ops::OpDefinition,
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| format!("encode: {e}"))
}

/// Methods that need nothing but their parameters. `None` = not ours.
pub fn call(
    method: &str,
    params: &str,
    parse: impl Fn(&str) -> Result<Value, String>,
) -> Option<Result<Value, String>> {
    let from = |f: &dyn Fn(Value) -> Result<Value, String>| Some(parse(params).and_then(f));
    match method {
        // New agent > opencode > Branch: the operator picked this folder in the sheet, so (unlike `git.create_worktree`, which
        // serves agents and needs a Muya workspace) any existing git folder is accepted. Same helper, same `.env` copy.
        "agents.create_worktree" => from(&|v| {
            let cwd = v["cwd"].as_str().filter(|c| std::path::Path::new(c).is_absolute()).ok_or("Choose a folder.")?;
            let branch = v["branch"].as_str().ok_or("Missing branch name.")?;
            let top = std::process::Command::new("git").args(["-C", cwd, "rev-parse", "--show-toplevel"]).output().map_err(|e| format!("git not found: {e}"))?;
            if !top.status.success() {
                return Err("This folder is not a git repository.".into());
            }
            let top = String::from_utf8_lossy(&top.stdout).trim().to_string();
            // A subfolder of the repo opens in the same subfolder of the new worktree.
            let rel = std::path::Path::new(cwd).strip_prefix(&top).map(|r| r.to_path_buf()).unwrap_or_default();
            let wt = muya_core::fs::create_worktree(top, branch.to_string())?;
            Ok(json!(std::path::Path::new(&wt).join(rel).to_string_lossy()))
        }),
        "agents.codex_bin" => {
            let bin = muya_core::codex::usable();
            before_start(Client::Codex, bin.is_some());
            Some(Ok(json!(bin)))
        }
        // Whether that Codex lists `--no-daemon`: the app then starts its TUI with it.
        "agents.codex_no_daemon" => Some(Ok(json!(muya_core::codex::no_daemon()))),
        "agents.codex_transcript" => from(&|v| {
            let id = v["sessionId"].as_str().ok_or("Missing Codex conversation id.")?;
            Ok(json!(muya_core::codex::transcript(id)?))
        }),
        "agents.codex_list" => Some(to_value(&muya_core::codex::list_sessions())),
        "agents.channels_supported" => Some(Ok(json!(agents::claude_channels_supported()))),
        "agents.bins" => Some(Ok({
            let (claude, opencode, codex) = (agents::claude_usable(), muya_core::opencode::opencode_usable(), muya_core::codex::usable());
            for (c, installed) in [(Client::Claude, claude.is_some()), (Client::Opencode, opencode.is_some()), (Client::Codex, codex.is_some())] {
                before_start(c, installed);
            }
            json!({
            "claude": claude,
            "opencode": opencode,
            "codex": codex,
            // Whether that opencode lists `--standalone` (capability probe): the app then starts its TUI with it.
            "opencodeStandalone": muya_core::opencode::opencode_standalone(),
            })
        })),
        "agents.stop" => from(&|v| {
            let p: StopParams =
                serde_json::from_value(v).map_err(|e| format!("bad parameters: {e}"))?;
            if p.id.trim().is_empty() || p.id.starts_with('-') {
                return Err("bad agent id".into());
            }
            Ok(json!(agents::stop_agent(p.id)?))
        }),
        "agents.kill" => from(&|v| {
            let p: KillParams =
                serde_json::from_value(v).map_err(|e| format!("bad parameters: {e}"))?;
            if let Some(id) = p.id.as_deref().filter(|s| !s.is_empty()) {
                if id.starts_with('-') {
                    return Err("bad agent id".into());
                }
            } else {
                // `kill 0` / `kill -1` would signal whole process groups, and the daemon must not
                // be able to be asked to terminate itself.
                match p.pid {
                    Some(pid)
                        if pid > 1
                            && pid != i64::from(std::process::id())
                            && pid <= i64::from(i32::MAX) => {}
                    Some(_) => return Err("refusing to signal that pid".into()),
                    None => return Err("no background id and no pid to kill".into()),
                }
            }
            Ok(json!(agents::kill_session(p.id, p.pid)?))
        }),
        "agents.touched_files" => from(&|v| {
            let p: TouchedParams =
                serde_json::from_value(v).map_err(|e| format!("bad parameters: {e}"))?;
            if !p.cwd.starts_with('/') {
                return Err("cwd must be an absolute folder path".into());
            }
            to_value(&agent_files::session_touched_files(p.cwd, p.session_id)?)
        }),
        "agent_ops.list" => Some(agent_ops::agent_ops_list().and_then(|l| to_value(&l))),
        "agent_ops.upsert" => from(&|v| {
            let p: OpParams =
                serde_json::from_value(v).map_err(|e| format!("bad parameters: {e}"))?;
            if !p.op.program.starts_with('/') {
                return Err("an operation's program must be an absolute path".into());
            }
            agent_ops::agent_ops_upsert(p.op)?;
            Ok(Value::Null)
        }),
        _ => None,
    }
}

/// `vault.lock`: forget the key and tell every attached app (same event as the Tauri app).
pub fn vault_lock(
    muyad: Option<std::sync::Arc<Muyad>>,
    vault: &muya_core::credstore::CredStore,
    providers: Option<&muya_core::background::providers::Providers>,
) -> Result<Value, String> {
    muya_core::credstore::lock_store(vault)?;
    // The operator's Lock ends model access that uses a secret; a lock after idle time does not (vault_idle).
    if let Some(providers) = providers {
        providers.operator_locked();
    }
    if let Some(m) = muyad {
        if let Some(gateway) = m.gateway() { gateway.vault_locked(); }
        m.emit_event("muya://vault-locked", &Value::Null)?;
    }
    Ok(Value::Null)
}
