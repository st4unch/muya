//! Codex CLI discovery and the local app-server interface used by Muya.

use crate::broker::AgentSession;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

fn command(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    if let Some(directory) = std::path::Path::new(bin)
        .parent()
        .filter(|p| p.is_absolute())
    {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let entries =
            std::iter::once(directory.to_path_buf()).chain(std::env::split_paths(&inherited));
        if let Ok(path) = std::env::join_paths(entries) {
            cmd.env("PATH", path);
        }
    }
    cmd
}

/// The `codex` Muya starts. While there is none the search is repeated after [`MISS_TTL`]: it may be installed while Muya runs.
pub fn usable() -> Option<&'static str> {
    static FOUND: Mutex<Lookup> = Mutex::new(Lookup { found: None, missed: None });
    FOUND.lock().unwrap_or_else(|e| e.into_inner()).get(MISS_TTL, find_usable)
}

const MISS_TTL: std::time::Duration = std::time::Duration::from_secs(15);

struct Lookup {
    found: Option<&'static str>,
    missed: Option<std::time::Instant>,
}

impl Lookup {
    fn get(&mut self, ttl: std::time::Duration, find: impl FnOnce() -> Option<String>) -> Option<&'static str> {
        if self.found.is_none() && self.missed.is_none_or(|at| at.elapsed() >= ttl) {
            self.found = find().map(|s| &*s.leak()); // at most once
            self.missed = Some(std::time::Instant::now());
        }
        self.found
    }
}

fn find_usable() -> Option<String> {
    let mut candidates = std::env::var_os("PATH")
        .as_deref()
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join("codex"))
        .filter(|candidate| candidate.is_file())
        .filter_map(|candidate| candidate.into_os_string().into_string().ok())
        .collect::<Vec<_>>();
    candidates.extend(crate::agents::bin_via_login_shell("codex"));
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(std::path::Path::new(&home).join(".local/bin/codex").to_string_lossy().into_owned());
    }
    candidates.extend(["codex", "/opt/homebrew/bin/codex", "/usr/local/bin/codex"].map(str::to_string));
    candidates.into_iter().find(|bin| {
        crate::opencode::output_capped(command(bin).args(["app-server", "--help"]), crate::opencode::CLI_TIMEOUT)
            .is_ok_and(|out| out.status.success())
    })
}

/// Can the installed Codex run its terminal UI without the shared background server (`--no-daemon`)? Newer versions otherwise
/// start the MCP servers inside that server, which is no descendant of the Muya tab, so Muya cannot tell which tab a tool call
/// comes from and refuses it. Asked of the binary itself and kept while its file is unchanged; an older Codex answers false.
pub fn no_daemon() -> bool {
    type Answer = Option<((std::time::SystemTime, u64), bool)>;
    static CAP: Mutex<Answer> = Mutex::new(None);
    let Some(bin) = usable() else { return false };
    let mut slot = CAP.lock().unwrap_or_else(|e| e.into_inner());
    let stamp = crate::opencode::binary_stamp(bin);
    if let (Some((st, ans)), Some(now)) = (*slot, stamp) {
        if st == now {
            return ans;
        }
    }
    let Ok(out) = crate::opencode::output_capped(command(bin).arg("--help"), crate::opencode::CLI_TIMEOUT) else { return false };
    let ans = help_lists_no_daemon(&String::from_utf8_lossy(&out.stdout));
    if let (true, Some(st)) = (out.status.success(), stamp) {
        *slot = Some((st, ans));
    }
    ans
}

pub const NO_DAEMON_FLAG: &str = "--no-daemon";

fn help_lists_no_daemon(help: &str) -> bool {
    crate::opencode::help_lists(help, NO_DAEMON_FLAG)
}

pub fn request(method: &str, params: Value) -> Result<Value, String> {
    let bin = usable().ok_or("Codex CLI was not found.")?;
    let mut child = command(bin)
        .args(["app-server", "--listen", "stdio://"])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start Codex: {e}"))?;
    let mut input = child.stdin.take().expect("piped Codex input");
    let output = child.stdout.take().expect("piped Codex output");
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["id"].as_i64() == Some(2) {
                let _ = tx.send(value);
                break;
            }
        }
    });
    let requests = [
        json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "muya", "version": env!("CARGO_PKG_VERSION")}}}),
        json!({"method": "initialized"}),
        json!({"id": 2, "method": method, "params": params}),
    ];
    let response = requests
        .iter()
        .try_for_each(|request| writeln!(input, "{request}"))
        .map_err(|e| format!("Could not send Codex request: {e}"))
        .and_then(|()| {
            rx.recv_timeout(Duration::from_secs(4))
                .map_err(|_| "Codex did not answer.".into())
        });
    drop(input);
    crate::schedules::kill_group(child.id() as i32, libc::SIGKILL);
    let _ = child.wait();
    let _ = reader.join();
    let response = response?;
    response.get("result").cloned().ok_or_else(|| {
        response["error"]["message"]
            .as_str()
            .unwrap_or("Codex rejected the request.")
            .to_string()
    })
}

fn map_thread(thread: &Value) -> Option<AgentSession> {
    let id = thread["id"].as_str()?;
    if !is_thread_id(id) {
        return None;
    }
    let cwd = thread["cwd"].as_str().unwrap_or_default();
    let name = ["name", "preview"].into_iter().find_map(|key| {
        thread[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });
    let status = match thread["status"]["type"].as_str() {
        Some("active") => "working",
        _ => "idle",
    };
    Some(AgentSession {
        id: id.to_string(),
        name: name
            .unwrap_or(id)
            .lines()
            .next()
            .unwrap_or(id)
            .chars()
            .take(96)
            .collect(),
        branch: thread["gitInfo"]["branch"]
            .as_str()
            .unwrap_or("—")
            .to_string(),
        worktree: cwd.to_string(),
        status: status.to_string(),
        created_at: thread["createdAt"]
            .as_i64()
            .map(|s| s.saturating_mul(1000).to_string())
            .unwrap_or_default(),
        agent: "codex".into(),
        ..AgentSession::default()
    })
}

/// The Codex thread list. Like opencode's (`opencode::Refresher`), it never holds a caller up: the app-server round trip
/// (hard limit 4 s in `request`) runs on a background thread, the first caller waits at most `CALLER_WAIT`, later callers get
/// the last good list at once, and a failed refresh keeps that list.
pub fn list_sessions() -> Vec<AgentSession> {
    static LIST: OnceLock<crate::opencode::Refresher<Vec<AgentSession>>> = OnceLock::new();
    LIST.get_or_init(|| crate::opencode::Refresher::new(Vec::new())).get(crate::opencode::CALLER_WAIT, |prev| {
        match list_sessions_uncached() {
            Some(rows) => (rows, Duration::from_secs(15)),
            None => (prev, Duration::from_secs(10)),
        }
    })
}

static LISTED: AtomicBool = AtomicBool::new(false);

/// Whether the last time that Codex was asked for its list it gave one. `list_sessions` itself cannot tell.
pub(crate) fn listed() -> bool {
    LISTED.load(Ordering::Relaxed)
}

fn list_sessions_uncached() -> Option<Vec<AgentSession>> {
    let rows = request("thread/list", json!({"limit": 100, "currentAccountOnly": true}))
        .ok()
        .and_then(|result| result["data"].as_array().map(|threads| threads.iter().filter_map(map_thread).collect()));
    LISTED.store(rows.is_some(), Ordering::Relaxed);
    rows
}

pub fn transcript(id: &str) -> Result<String, String> {
    if !is_thread_id(id) {
        return Err("Invalid Codex conversation id.".into());
    }
    let result = request("thread/read", json!({"threadId": id, "includeTurns": true}))?;
    let thread = &result["thread"];
    let turns = thread["turns"]
        .as_array()
        .ok_or("Codex did not return the conversation.")?;
    let mut output = format!("# Session {id}\n");
    for turn in turns {
        for item in turn["items"].as_array().into_iter().flatten() {
            if item["type"] == "userMessage" {
                output.push_str("\n## User\n\n");
                for part in item["content"].as_array().into_iter().flatten() {
                    if let Some(text) = part["text"].as_str() {
                        output.push_str(text);
                        output.push('\n');
                    }
                }
            } else if item["type"] == "agentMessage" {
                if let Some(text) = item["text"].as_str() {
                    output.push_str("\n## Codex\n\n");
                    output.push_str(text);
                    output.push('\n');
                }
            }
        }
    }
    Ok(output)
}

pub fn list_mcps() -> Vec<crate::fs::ClaudeMcp> {
    use crate::inventory::tools::{run_command, Outcome, Resolver, RunEnd, CLI_STDOUT_CAP};
    // D21/D22: a bounded lookup and a bounded call; a timeout or any failure is "no Codex rows".
    let Outcome::Found(bin) = Resolver::shared().resolve("codex").outcome else {
        return Vec::new();
    };
    let mut cmd = command(&bin.to_string_lossy());
    cmd.args(["mcp", "list", "--json"]);
    let run = run_command(cmd, Instant::now() + Duration::from_secs(4), CLI_STDOUT_CAP, false);
    if !matches!(run.end, RunEnd::Exited(Some(0))) {
        return Vec::new();
    }
    serde_json::from_slice::<Vec<Value>>(&run.stdout)
        .unwrap_or_default()
        .iter()
        .filter_map(|row| {
            let name = row["name"].as_str()?;
            let transport = &row["transport"];
            Some(crate::fs::ClaudeMcp {
                name: name.to_string(),
                // D12: program token or scheme + host only.
                command: match (transport["command"].as_str(), transport["url"].as_str()) {
                    (Some(c), _) => crate::inventory::names::program_token(c),
                    (None, Some(u)) => crate::inventory::names::url_host(u),
                    (None, None) => String::new(),
                },
                description: if row["enabled"] == false {
                    "Disabled".into()
                } else {
                    String::new()
                },
                agent: "codex".into(),
            })
        })
        .collect()
}

pub fn install_mcp(name: String, executable: String, args: Vec<String>) -> Result<(), String> {
    let bin = usable().ok_or("Codex CLI was not found.")?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        || name.starts_with('-')
    {
        return Err("Invalid MCP server name.".into());
    }
    let out = command(bin)
        .args(["mcp", "add", &name, "--", &executable])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn is_thread_id(id: &str) -> bool {
    let lengths = [8, 4, 4, 4, 12];
    let pieces: Vec<_> = id.split('-').collect();
    pieces.len() == lengths.len()
        && pieces
            .iter()
            .zip(lengths)
            .all(|(part, len)| part.len() == len && part.bytes().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Clone)]
pub struct Terminal {
    pub thread_id: Option<String>,
}

// ---- which conversation a tab's Codex runs -------------------------------------------------------------------------
// The TUI's own process does not show it: since the shared app-server daemon, that daemon writes every conversation's
// file. So a file is matched to the TUI that was running, in its folder, when the conversation began. No match is better
// than a wrong one: a restored tab would continue somebody else's conversation.

/// A conversation begins within this long of the TUI that starts it.
const START_WINDOW_MS: u64 = 30_000;
/// A file seen this soon after it appeared was made by a TUI that is still in the process list.
const FRESH_MS: u64 = 60_000;
/// Process start times and thread ids come from different clocks' roundings.
const SLACK_MS: u64 = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rollout {
    id: String,
    cwd: String,
    created_ms: u64,
    /// When the file was made: with the first message, which can be long after `created_ms`.
    appeared_ms: u64,
}

/// A running Codex TUI. `argv_id`: the thread of `codex resume <id>`.
#[derive(Debug, Clone)]
struct Tui {
    pid: i32,
    cwd: String,
    started_ms: u64,
    argv_id: Option<String>,
}

/// Milliseconds of a UUIDv7, the id Codex gives a thread.
fn thread_created_ms(id: &str) -> Option<u64> {
    (is_thread_id(id) && id.as_bytes()[14] == b'7').then(|| u64::from_str_radix(&format!("{}{}", &id[..8], &id[9..13]), 16).ok())?
}

/// The first line of a rollout file; only a conversation a person holds in the TUI (no `codex exec`, no subagent).
fn parse_rollout_header(line: &str, appeared_ms: u64) -> Option<Rollout> {
    let v: Value = serde_json::from_str(line).ok()?;
    let p = &v["payload"];
    if p["originator"] != "codex-tui" || !p["parent_thread_id"].is_null() {
        return None;
    }
    let id = p["id"].as_str()?;
    Some(Rollout { id: id.to_string(), cwd: p["cwd"].as_str()?.to_string(), created_ms: thread_created_ms(id)?, appeared_ms })
}

type RolloutCache = std::collections::HashMap<PathBuf, Option<Rollout>>;

/// Conversations created at or after `since_ms` under `<root>/YYYY/MM/DD`, newest days first.
fn read_rollouts(root: &Path, since_ms: u64, cache: &mut RolloutCache) -> Vec<Rollout> {
    fn sorted(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        v.sort_by(|a, b| b.cmp(a));
        v
    }
    let mut out = Vec::new();
    for day in sorted(root).iter().flat_map(|y| sorted(y)).flat_map(|m| sorted(&m)) {
        let mut newest = 0;
        for file in sorted(&day) {
            let Some(created) = file
                .file_name()
                .and_then(|n| n.to_str()?.strip_suffix(".jsonl"))
                .and_then(|n| thread_created_ms(n.get(n.len().checked_sub(36)?..)?))
            else {
                continue;
            };
            newest = newest.max(created);
            if created < since_ms {
                continue;
            }
            if let Some(r) = cache.get(&file) {
                out.extend(r.clone());
                continue;
            }
            let Ok(f) = std::fs::File::open(&file) else { continue };
            let appeared = f.metadata().and_then(|m| m.created()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
            let mut line = String::new();
            let read = BufReader::new(std::io::Read::take(f, 1 << 20)).read_line(&mut line);
            if read.is_err() || !line.ends_with('\n') {
                continue; // still being written: read again next time
            }
            let r = parse_rollout_header(&line, appeared);
            out.extend(r.clone());
            cache.insert(file, r);
        }
        // A day folder is named in local time, so one more day is read before the older ones are left alone.
        if newest > 0 && newest.saturating_add(86_400_000) < since_ms {
            break;
        }
    }
    out
}

#[derive(Default)]
struct Attribution {
    /// By (pid, start): a reused pid is another Codex.
    ids: std::collections::HashMap<(i32, u64), String>,
    /// Every conversation is judged once, when it is first seen: a tab closing later must not hand its thread to another.
    judged: std::collections::HashSet<String>,
}

impl Attribution {
    /// The conversation of each TUI, in order; `None` where it is not certain.
    fn update(&mut self, tuis: &[Tui], rollouts: &[Rollout], now_ms: u64) -> Vec<Option<String>> {
        self.ids.retain(|k, _| tuis.iter().any(|t| (t.pid, t.started_ms) == *k));
        for t in tuis {
            if let Some(id) = &t.argv_id {
                self.ids.entry((t.pid, t.started_ms)).or_insert_with(|| id.clone());
            }
        }
        let mut new: Vec<&Rollout> = rollouts.iter().filter(|r| !self.judged.contains(&r.id)).collect();
        new.sort_by_key(|r| r.created_ms);
        for r in new {
            self.judged.insert(r.id.clone());
            if self.ids.values().any(|id| *id == r.id) {
                continue;
            }
            let here: Vec<&Tui> = tuis.iter().filter(|t| t.cwd == r.cwd && t.started_ms <= r.created_ms + SLACK_MS).collect();
            let started_it: Vec<&&Tui> = here
                .iter()
                .filter(|t| r.created_ms.saturating_sub(t.started_ms) <= START_WINDOW_MS && !self.ids.contains_key(&(t.pid, t.started_ms)))
                .collect();
            let owner = match (started_it.as_slice(), here.as_slice()) {
                ([one], _) => Some(**one),
                // `/new` in the only Codex of the folder.
                ([], [one]) if now_ms.saturating_sub(r.appeared_ms) <= FRESH_MS => Some(*one),
                _ => None,
            };
            if let Some(t) = owner {
                self.ids.insert((t.pid, t.started_ms), r.id.clone());
            }
        }
        tuis.iter().map(|t| self.ids.get(&(t.pid, t.started_ms)).cloned()).collect()
    }
}

#[derive(Debug, Clone, Copy)]
struct Proc {
    pid: i32,
    ppid: i32,
    sid: i32,
    pgid: i32,
    /// The foreground process group of its terminal.
    tpgid: i32,
}

/// The Codex a tab shows: in the foreground and not started by another Codex. Any program in the tab can be called `codex`
/// and carry somebody's thread id, so a background or child process never names the conversation.
fn tab_leader(procs: &[Proc]) -> Option<i32> {
    procs.iter().filter(|p| p.pgid == p.tpgid && !procs.iter().any(|q| q.pid == p.ppid)).map(|p| p.pid).min()
}

fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut i: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    (unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut i as *mut libc::proc_bsdinfo).cast(), size) } == size).then_some(i)
}

pub(crate) fn sessions_root() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")))
        .map(|d| d.join("sessions"))
}

pub fn terminal(leader: i32) -> Option<Terminal> {
    use std::collections::HashMap;
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    #[derive(Default)]
    struct State {
        snapshot: Option<(Instant, HashMap<i32, Terminal>)>,
        attribution: Attribution,
        cache: RolloutCache,
    }
    static STATE: Mutex<Option<State>> = Mutex::new(None);
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    if let Some((at, terminals)) = &state.snapshot {
        if at.elapsed() < Duration::from_secs(2) {
            return terminals.get(&leader).cloned();
        }
    }
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let codex_pids = system
        .processes()
        .values()
        .filter_map(|p| {
            let name = p.name().to_str()?;
            (name == "codex"
                || name.starts_with("codex-aarch64-")
                || name.starts_with("codex-x86_64-"))
            .then_some(p.pid())
        })
        .collect::<Vec<_>>();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&codex_pids),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always).with_cwd(UpdateKind::Always),
    );
    let mut procs: HashMap<i32, Vec<Proc>> = HashMap::new();
    let mut tuis: Vec<Tui> = Vec::new();
    for pid in codex_pids {
        let Ok(pid_value) = i32::try_from(pid.as_u32()) else {
            continue;
        };
        let sid = unsafe { libc::getsid(pid_value) };
        if sid <= 0 {
            continue;
        }
        let (Some(process), Some(info)) = (system.process(pid), bsd_info(pid_value)) else {
            continue;
        };
        let mut argv = process.cmd().iter().skip(1).filter_map(|arg| arg.to_str());
        let first = argv.next();
        if matches!(
            first,
            Some("app-server" | "exec" | "mcp" | "login" | "completion" | "--help" | "--version")
        ) {
            continue;
        }
        // A resume argument identifies that exact conversation. A fork gets a new id; the
        // argument to the fork command belongs to its source, never the terminal's own thread.
        let argv_id = if first == Some("resume") {
            argv.find(|arg| is_thread_id(arg)).map(str::to_string)
        } else {
            None
        };
        procs.entry(sid).or_default().push(Proc { pid: pid_value, ppid: info.pbi_ppid as i32, sid, pgid: info.pbi_pgid as i32, tpgid: info.e_tpgid as i32 });
        tuis.push(Tui {
            pid: pid_value,
            cwd: process.cwd().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default(),
            started_ms: info.pbi_start_tvsec * 1000 + info.pbi_start_tvusec / 1000,
            argv_id,
        });
    }
    // A Codex started by another one is part of it, not a second candidate for the folder's conversations.
    let all: Vec<Proc> = procs.values().flatten().copied().collect();
    tuis.retain(|t| all.iter().find(|p| p.pid == t.pid).is_some_and(|p| !all.iter().any(|q| q.pid == p.ppid && q.sid == p.sid)));
    let rollouts = match (tuis.iter().map(|t| t.started_ms).min(), sessions_root()) {
        (Some(oldest), Some(root)) => read_rollouts(&root, oldest.saturating_sub(SLACK_MS), &mut state.cache),
        _ => Vec::new(),
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let ids = state.attribution.update(&tuis, &rollouts, now);
    let terminals: HashMap<i32, Terminal> = procs
        .iter()
        .filter_map(|(sid, p)| {
            let pid = tab_leader(p)?;
            let thread_id = tuis.iter().position(|t| t.pid == pid).and_then(|i| ids[i].clone());
            Some((*sid, Terminal { thread_id }))
        })
        .collect();
    let result = terminals.get(&leader).cloned();
    state.snapshot = Some((Instant::now(), terminals));
    result
}

#[cfg(test)]
mod thread_tests {
    use super::*;

    #[test]
    fn a_codex_installed_later_is_found_and_then_kept() {
        let mut l = Lookup { found: None, missed: None };
        let hour = std::time::Duration::from_secs(3600);
        assert_eq!(l.get(hour, || None), None);
        assert_eq!(l.get(hour, || panic!("asked again too soon")), None);
        assert_eq!(l.get(std::time::Duration::ZERO, || Some("/x/codex".into())), Some("/x/codex"));
        assert_eq!(l.get(std::time::Duration::ZERO, || panic!("asked again after it was found")), Some("/x/codex"));
    }

    /// A UUIDv7 made at `ms`; `n` keeps ids of one millisecond apart.
    fn id_at(ms: u64, n: u64) -> String {
        let h = format!("{ms:012x}");
        format!("{}-{}-7000-8000-{n:012x}", &h[..8], &h[8..])
    }
    const T0: u64 = 1_797_683_082_000;
    fn tui(pid: i32, cwd: &str, after_s: u64, id: Option<&str>) -> Tui {
        Tui { pid, cwd: cwd.into(), started_ms: T0 + after_s * 1000, argv_id: id.map(str::to_owned) }
    }
    fn roll(cwd: &str, after_s: u64, appeared_s: u64) -> Rollout {
        Rollout { id: id_at(T0 + after_s * 1000, after_s), cwd: cwd.into(), created_ms: T0 + after_s * 1000, appeared_ms: T0 + appeared_s * 1000 }
    }
    fn at(s: u64) -> u64 {
        T0 + s * 1000
    }

    #[test]
    fn rollout_header_keeps_only_conversations_a_person_started_in_the_tui() {
        let id = id_at(T0, 1);
        let line = |extra: &str| format!(r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":"/w/a","originator":"codex-tui"{extra}}}}}"#);
        assert_eq!(parse_rollout_header(&line(""), 7), Some(Rollout { id: id.clone(), cwd: "/w/a".into(), created_ms: T0, appeared_ms: 7 }));
        assert_eq!(parse_rollout_header(&line(r#","parent_thread_id":null"#), 7).map(|r| r.id), Some(id.clone()));
        assert_eq!(parse_rollout_header(&line(r#","parent_thread_id":"x""#), 7), None, "a subagent's thread is not the tab's");
        assert_eq!(parse_rollout_header(&line("").replace("codex-tui", "codex_exec"), 7), None);
        assert_eq!(parse_rollout_header(&line("").replace(&id, "../../x"), 7), None);
        assert_eq!(parse_rollout_header("{", 7), None);
    }

    #[test]
    fn a_codex_without_the_no_daemon_flag_is_told_apart() {
        assert!(help_lists_no_daemon("Options:\n      --no-daemon\n          Run without the shared background server"));
        assert!(!help_lists_no_daemon("Options:\n      --no-daemon-log\n      --no-alt-screen"));
    }

    #[test]
    fn a_fresh_codex_gets_the_conversation_it_started() {
        let mut a = Attribution::default();
        let t = [tui(10, "/w/a", 0, None)];
        assert_eq!(a.update(&t, &[], at(5)), vec![None]);
        // The file appears with the first message, long after the thread was made.
        let r = roll("/w/a", 3, 600);
        assert_eq!(a.update(&t, &[roll("/w/b", 3, 600), r.clone()], at(601)), vec![Some(r.id)]);
    }

    #[test]
    fn a_new_conversation_in_the_same_tab_replaces_the_old_id() {
        let mut a = Attribution::default();
        let old = id_at(T0 - 9_000_000, 9);
        let t = [tui(10, "/w/a", 0, Some(&old))];
        assert_eq!(a.update(&t, &[], at(5)), vec![Some(old)]);
        let r = roll("/w/a", 900, 905);
        assert_eq!(a.update(&t, &[r.clone()], at(906)), vec![Some(r.id)]);
    }

    #[test]
    fn two_tabs_in_one_folder_each_get_their_own_or_none() {
        let mut a = Attribution::default();
        let (r1, r2) = (roll("/w/a", 3, 4), roll("/w/a", 103, 104));
        let t = [tui(10, "/w/a", 0, None), tui(11, "/w/a", 100, None)];
        assert_eq!(a.update(&t, &[r2.clone(), r1.clone()], at(105)), vec![Some(r1.id.clone()), Some(r2.id.clone())]);
        // Either tab may have typed /new: nobody gets it, both keep what they had.
        assert_eq!(a.update(&t, &[r2.clone(), r1.clone(), roll("/w/a", 500, 501)], at(502)), vec![Some(r1.id), Some(r2.id)]);
        // Started together: a guess could swap the two conversations.
        let mut b = Attribution::default();
        let t = [tui(10, "/w/a", 0, None), tui(11, "/w/a", 1, None)];
        assert_eq!(b.update(&t, &[roll("/w/a", 4, 5)], at(6)), vec![None, None]);
    }

    #[test]
    fn a_conversation_of_a_closed_tab_is_not_taken_over() {
        // A daemon that starts later sees one Codex and a thread somebody else made long ago in that folder.
        let mut a = Attribution::default();
        let t = [tui(10, "/w/a", 0, None)];
        assert_eq!(a.update(&t, &[roll("/w/a", 900, 905)], at(5000)), vec![None]);
        // It made a thread before this Codex started: never its own.
        assert_eq!(a.update(&[tui(12, "/w/a", 5000, None)], &[roll("/w/a", 4000, 5001)], at(5002)), vec![None]);
        // A pid reused by another Codex does not inherit the id.
        let mut b = Attribution::default();
        let r = roll("/w/a", 3, 4);
        assert_eq!(b.update(&t, &[r.clone()], at(5)), vec![Some(r.id.clone())]);
        assert_eq!(b.update(&[tui(10, "/w/a", 2000, None)], &[r], at(2001)), vec![None]);
    }

    #[test]
    fn a_thread_another_tab_resumed_is_not_given_away() {
        let mut a = Attribution::default();
        let r = roll("/w/a", 3, 4);
        let t = [tui(10, "/w/a", 0, None), tui(11, "/w/a", 50, Some(&r.id))];
        assert_eq!(a.update(&t, &[r.clone()], at(60)), vec![None, Some(r.id)]);
    }

    #[test]
    fn only_the_foreground_top_level_codex_names_a_tab() {
        let p = |pid, ppid, pgid, tpgid| Proc { pid, ppid, sid: 1, pgid, tpgid };
        assert_eq!(tab_leader(&[p(10, 1, 10, 10), p(11, 10, 10, 10)]), Some(10), "a child `codex resume <other id>` never names the tab");
        assert_eq!(tab_leader(&[p(10, 1, 10, 20)]), None, "in the background");
        assert_eq!(tab_leader(&[p(12, 1, 12, 13), p(13, 1, 13, 13)]), Some(13));
        assert_eq!(tab_leader(&[]), None);
    }

    #[test]
    fn rollouts_are_read_from_the_day_folders() {
        let d = tempfile::tempdir().unwrap();
        let day = |p: &str| {
            let p = d.path().join(p);
            std::fs::create_dir_all(&p).unwrap();
            p
        };
        let put = |dir: &Path, ms: u64, extra: &str| {
            let id = id_at(ms, 1);
            std::fs::write(dir.join(format!("rollout-x-{id}.jsonl")), format!("{{\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/w\",\"originator\":\"codex-tui\"{extra}}}}}\nrest\n")).unwrap();
            id
        };
        let (d1, d2) = (day("2026/12/18"), day("2026/12/19"));
        let new = put(&d2, T0, "");
        put(&d1, T0 - 200_000_000, "");
        std::fs::write(d2.join("notes.txt"), "x").unwrap();
        let mut cache = std::collections::HashMap::new();
        assert_eq!(read_rollouts(d.path(), T0 - 5000, &mut cache).into_iter().map(|r| r.id).collect::<Vec<_>>(), vec![new]);
        assert_eq!(read_rollouts(&d.path().join("absent"), 0, &mut cache), vec![]);
    }
}
