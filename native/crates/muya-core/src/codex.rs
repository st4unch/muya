//! Codex CLI discovery and the local app-server interface used by Muya.

use crate::broker::AgentSession;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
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

pub fn usable() -> Option<&'static str> {
    static BIN: OnceLock<Option<String>> = OnceLock::new();
    BIN.get_or_init(|| {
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
            candidates.push(
                std::path::Path::new(&home)
                    .join(".local/bin/codex")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        candidates.extend(
            ["codex", "/opt/homebrew/bin/codex", "/usr/local/bin/codex"].map(str::to_string),
        );
        candidates.into_iter().find(|bin| {
            crate::opencode::output_capped(command(bin).args(["app-server", "--help"]), crate::opencode::CLI_TIMEOUT)
                .is_ok_and(|out| out.status.success())
        })
    })
    .as_deref()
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

fn list_sessions_uncached() -> Option<Vec<AgentSession>> {
    request("thread/list", json!({"limit": 100, "currentAccountOnly": true}))
        .ok()
        .and_then(|result| result["data"].as_array().map(|threads| threads.iter().filter_map(map_thread).collect()))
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

pub fn terminal(leader: i32) -> Option<Terminal> {
    use std::collections::HashMap;
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    type Snapshot = Option<(Instant, HashMap<i32, Terminal>)>;
    static SNAPSHOT: Mutex<Snapshot> = Mutex::new(None);
    let mut snapshot = SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, terminals)) = &*snapshot {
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
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let mut terminals = HashMap::new();
    for pid in codex_pids {
        let Ok(pid_value) = i32::try_from(pid.as_u32()) else {
            continue;
        };
        let sid = unsafe { libc::getsid(pid_value) };
        if sid <= 0 {
            continue;
        }
        let Some(process) = system.process(pid) else {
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
        let thread_id = if first == Some("resume") {
            argv.find(|arg| is_thread_id(arg)).map(str::to_string)
        } else {
            None
        };
        let entry = terminals.entry(sid).or_insert(Terminal { thread_id: None });
        if thread_id.is_some() {
            entry.thread_id = thread_id;
        }
    }
    let result = terminals.get(&leader).cloned();
    *snapshot = Some((Instant::now(), terminals));
    result
}
