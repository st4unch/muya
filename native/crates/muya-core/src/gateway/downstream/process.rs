use std::{
    ffi::OsString,
    future::pending,
    os::unix::fs::PermissionsExt,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rmcp::{
    model::{CallToolRequestParams, PaginatedRequestParams},
    service::{NotificationContext, Peer, RunningService},
    transport::async_rw::AsyncRwTransport,
    ClientHandler, RoleClient, ServiceExt,
};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    sync::{mpsc, Notify, OwnedSemaphorePermit},
};

use super::{
    arguments_for, bounded_result, config::Transport, Definition, Failure, Gateway, Record, Result, Secret,
    VaultAccess,
};
use muya_tool_catalog::{parse_id, ToolId};

use super::{nested, fs, json, policy, CancellationToken, CatalogEntry, Path, PathBuf, Value};

/// What one `run` learned about the call, for the audit: the tool the name resolved to and the policy's decision
/// (`allow`, `approved` or `deny`).
pub struct Audited {
    pub result: Result<Value>,
    pub canonical: Option<String>,
    pub decision: &'static str,
    /// The tool that the id of a running call stands for.
    pub id: Option<String>,
}

struct Meta {
    canonical: Option<String>,
    decision: &'static str,
}

pub(super) type BackgroundCall<'a> = (&'a crate::background::manager::Manager, &'a crate::background::tools::Guest);

/// For the search and describe tools of another gateway.
const METADATA_TIMEOUT: Duration = Duration::from_secs(60);
const START_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const FRAME_LIMIT: usize = 1024 * 1024;
const MAX_TOOLS: usize = 300;

#[derive(Clone)]
pub(super) struct ListChanges(mpsc::Sender<()>);

impl ClientHandler for ListChanges {
    async fn on_tool_list_changed(&self, _: NotificationContext<RoleClient>) {
        let _ = self.0.try_send(());
    }
}

struct Activity {
    calls: usize,
    last: Instant,
    closed: bool,
}

pub(super) struct Connection {
    peer: Peer<RoleClient>,
    pub cancel: CancellationToken,
    activity: Mutex<Activity>,
    wakeup: Notify,
    secrets: Arc<Vec<Secret>>,
}

struct Lease(Arc<Connection>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.0.activity.lock().unwrap();
        state.calls -= 1;
        state.last = Instant::now();
        if state.closed && state.calls == 0 {
            self.0.cancel.cancel();
        }
        self.0.wakeup.notify_one();
    }
}

impl Connection {
    fn lease(self: &Arc<Self>) -> Option<Lease> {
        let mut activity = self.activity.lock().unwrap();
        if activity.closed || self.cancel.is_cancelled() {
            return None;
        }
        activity.calls += 1;
        self.wakeup.notify_one();
        Some(Lease(self.clone()))
    }

    pub(super) fn drain(&self) {
        let mut activity = self.activity.lock().unwrap();
        activity.closed = true;
        if activity.calls == 0 {
            self.cancel.cancel();
        }
    }

    fn deadline(&self, idle: Duration) -> Option<Instant> {
        let activity = self.activity.lock().unwrap();
        (activity.calls == 0).then(|| activity.last + idle)
    }

    fn expire(&self, idle: Duration) -> bool {
        let mut activity = self.activity.lock().unwrap();
        if activity.calls != 0 || activity.last.elapsed() < idle {
            return false;
        }
        activity.closed = true;
        self.cancel.cancel();
        true
    }
}

/// stdio helpers can spawn children. The leader's process group belongs to this
/// connection, so closing a connection also cleans up its helpers.
pub(super) struct ChildGroup {
    pub(super) child: Child,
    pub(super) pid: u32,
}

impl Drop for ChildGroup {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.pid as i32), libc::SIGKILL) };
    }
}

const STDERR_KEEP: usize = 2048;

/// The last bytes a child wrote to stderr. A task reads the pipe so the child never blocks on it, and
/// keeps only the tail. The task ends at end-of-file, when every writer of the pipe is gone: the
/// connection kills the whole process group when it is dropped. It is never aborted while the
/// child runs, because closing the pipe would hand the child a broken stderr.
struct StderrTail {
    bytes: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<()>,
}

impl StderrTail {
    fn new(mut pipe: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let keep = bytes.clone();
        let task = tokio::spawn(async move {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut tail = keep.lock().unwrap();
                tail.extend_from_slice(&chunk[..n]);
                let extra = tail.len().saturating_sub(STDERR_KEEP);
                tail.drain(..extra);
            }
        });
        Self { bytes, task }
    }

    /// Gives the reader a moment to drain a child that just died, then returns what it printed.
    async fn finish(self) -> Vec<u8> {
        let Self { bytes, mut task } = self;
        if tokio::time::timeout(Duration::from_millis(300), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
        let tail = bytes.lock().unwrap().clone();
        tail
    }
}

/// The last few non-empty lines of a child's stderr, with every known secret redacted and control
/// characters removed, ready to show to the operator.
pub(super) fn stderr_summary(tail: &[u8], secrets: &[Secret]) -> String {
    let text = String::from_utf8_lossy(tail);
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect();
    let lines: Vec<&str> = clean
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let last = &lines[lines.len().saturating_sub(3)..];
    crate::secret_refs::redact(&last.join(" | "), secrets)
}

struct Started {
    child: Option<ChildGroup>,
    service: RunningService<RoleClient, ListChanges>,
    changes: mpsc::Receiver<()>,
    secrets: Arc<Vec<Secret>>,
    tools: Vec<CatalogEntry>,
}

struct Pending<'a> {
    gateway: &'a Gateway,
    name: &'a str,
    token: CancellationToken,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.gateway
            .state
            .lock()
            .unwrap()
            .starting
            .remove(self.name);
    }
}

pub(super) async fn login_path(home: &Path, initial: &OsString) -> Option<OsString> {
    let shell = std::env::var_os("SHELL")
        .filter(|s| Path::new(s).is_absolute())
        .or_else(|| crate::agents::login_identity().map(|(shell, _)| shell))?;
    let mut command = Command::new(shell);
    command
        .env_clear()
        .env("HOME", home)
        .env("PATH", initial)
        .current_dir(home)
        .args(["-l", "-c", "printf '\\nmuya-gateway-path=%s\\n' \"$PATH\""])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    let child = command.spawn().ok()?;
    let mut group = ChildGroup {
        pid: child.id()?,
        child,
    };
    let mut stdout = group.child.stdout.take()?.take(16384);
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(1), stdout.read_to_end(&mut bytes))
        .await
        .ok()?
        .ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    text.lines()
        .rev()
        .find_map(|s| s.strip_prefix("muya-gateway-path="))
        .map(OsString::from)
}

async fn executable(command: &str, home: &Path) -> Option<(PathBuf, OsString)> {
    let initial =
        std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let login = login_path(home, &initial).await;
    let dirs: Vec<_> = std::env::split_paths(&initial)
        .chain(login.iter().flat_map(std::env::split_paths))
        .filter(|p| p.is_absolute())
        .collect();
    let file = if Path::new(command).is_absolute() {
        PathBuf::from(command)
    } else {
        dirs.iter().map(|dir| dir.join(command)).find(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })?
    };
    let path =
        std::env::join_paths(file.parent().into_iter().map(Path::to_path_buf).chain(dirs)).ok()?;
    Some((file, path))
}

fn path_rule(name: &str, path: &Path) -> String {
    format!("({name} {})", json!(path.to_string_lossy()))
}

/// A folder under the home directory that a package runner needs, and whether it also writes there.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Grant {
    pub(super) path: PathBuf,
    pub(super) write: bool,
    /// Only this folder itself, not what is below it.
    pub(super) exact: bool,
}

/// What a sandboxed package runner gets: folders to open, and the variables that point the runner at them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Runtime {
    pub(super) grants: Vec<Grant>,
    /// Variables to set on the child; the server's own configuration is never overridden.
    pub(super) env: Vec<(String, String)>,
}

/// The folders and variables the known package runners need, so `uv run`, `uvx`, `npx` or `bunx` start
/// inside the sandbox. `names` are the program names to look at (the command, what it resolves to, and the
/// first argument of a wrapper). `private` is a folder Muya owns: the runner's caches, installed tools and
/// downloaded interpreters live in `private/<runtime>/`, the only place it may write, so sandboxed code can
/// never change what the operator runs outside the sandbox. The operator's own installs stay readable. A
/// location the operator set through the server's own variables wins, and only absolute paths count. The
/// caller keeps the credential deny rules after these grants. `work` is the server's working folder.
pub(super) fn runtime_setup(home: &Path, private: &Path, work: &Path, names: &[String], env: &[(String, String)]) -> Runtime {
    let read = |rel: &str| Grant { path: home.join(rel), write: false, exact: false };
    let mut out = Runtime::default();
    // Point `key` at `private/<runtime>/<dir>` and open it for writing, unless the operator chose a folder.
    let own = |out: &mut Runtime, key: &str, runtime: &str, dir: &str| {
        if let Some((_, v)) = env.iter().find(|(k, _)| k == key) {
            if Path::new(v).is_absolute() {
                out.grants.push(Grant { path: PathBuf::from(v), write: true, exact: false });
            }
            return;
        }
        let path = private.join(runtime).join(dir);
        out.env.push((key.into(), path.to_string_lossy().into_owned()));
        out.grants.push(Grant { path, write: true, exact: false });
    };
    let mut seen = std::collections::HashSet::new();
    for name in names {
        match name.as_str() {
            "uv" | "uvx" if seen.insert("uv") => {
                for (key, dir) in [
                    ("UV_CACHE_DIR", "cache"),
                    ("UV_TOOL_DIR", "tools"),
                    ("UV_TOOL_BIN_DIR", "bin"),
                    ("UV_PYTHON_INSTALL_DIR", "python"),
                ] {
                    own(&mut out, key, "uv", dir);
                }
                out.grants.extend([
                    read(".cache/uv"),
                    read(".local/share/uv"),
                    read(".local/bin"),
                    read(".config/uv"),
                ]);
            }
            "npm" | "npx" | "node" | "pnpm" | "pnpx" | "corepack" if seen.insert("npm") => {
                own(&mut out, "npm_config_cache", "npm", "cache");
                out.grants.extend([
                    read(".nvm"),
                    read(".volta"),
                    read(".fnm"),
                    read(".local/share/fnm"),
                ]);
            }
            "bun" | "bunx" if seen.insert("bun") => {
                own(&mut out, "BUN_INSTALL_CACHE_DIR", "bun", "cache");
                out.grants.push(read(".bun"));
                // Bun reads every folder on the way up from its working directory at startup and refuses to
                // run without it. Listing those folders is all this opens, not what is in them.
                out.grants.extend(work.ancestors().skip(1).filter(|p| *p != Path::new("/")).map(|p| Grant {
                    path: p.to_path_buf(),
                    write: false,
                    exact: true,
                }));
            }
            "pipx" if seen.insert("pipx") => {
                out.grants.extend([read(".local/pipx"), read(".local/share/pipx")]);
            }
            _ => {}
        }
    }
    out
}

/// Program names to match against the runtime table.
fn runtime_names(command: &str, executable: &Path, args: &[String]) -> Vec<String> {
    let base = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut names: Vec<String> = [
        base(Path::new(command)),
        base(executable),
        fs::canonicalize(executable).ok().and_then(|p| base(&p)),
        // `env uvx …`, `sh -c`-less wrappers: the first argument names the real program.
        args.first().and_then(|a| base(Path::new(a))),
    ]
    .into_iter()
    .flatten()
    .collect();
    names.dedup();
    names
}

const SYSTEM_READ: &[&str] = &[
    "/System", "/usr", "/bin", "/sbin", "/opt/homebrew", "/Library/Apple",
    "/private/etc", "/private/var/db/dyld", "/private/var/db/timezone",
];

pub(super) fn agent_read_paths(home: &Path, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    use crate::background::sandbox::{in_secrets, overlaps_secrets, settled};
    const PROTECTED: &str = "Sandbox paths cannot include the home folder or protected folders.";
    paths.iter().map(|path| {
        // Before anything else: the answer must not tell what exists in there.
        if path.is_absolute() && in_secrets(home, &settled(path)) {
            return Err(Failure::bad(PROTECTED));
        }
        let folder = fs::canonicalize(path).ok().filter(|p| p.is_dir())
            .ok_or_else(|| Failure::bad("Sandbox paths must be existing absolute folders."))?;
        if !path.is_absolute() || overlaps_secrets(home, &folder) {
            return Err(Failure::bad(PROTECTED));
        }
        Ok(folder)
    }).collect()
}

impl Gateway {
    pub(super) fn check_script_access(&self, definition: &Definition) -> Result<()> {
        let Transport::Stdio { command, args } = &definition.transport else { return Ok(()) };
        let executable = Path::new(command);
        let canonical_executable = if executable.is_absolute() { fs::canonicalize(executable).ok() } else { None };
        let work = self.dir.join("gateway-work").join(&definition.name);
        let own = crate::background::sandbox::settled(&work);
        let names = runtime_names(command, executable, args);
        let interpreter = names.iter().any(|name| matches!(name.as_str(),
            "python" | "python3" | "node" | "deno" | "bun" | "uv" | "sh" | "bash" | "zsh" | "ruby" | "perl" | "php" | "lua"));
        let runtime = runtime_setup(&self.home, &self.dir.join("sandbox-runtimes"), &work, &names, &[]);
        let roots = SYSTEM_READ.iter().copied().map(PathBuf::from)
            .chain([work]).chain(definition.sandbox.paths.iter().cloned())
            .chain(runtime.grants.iter().filter(|g| !g.exact).map(|g| g.path.clone()));
        let roots: Vec<_> = roots.filter_map(|p| fs::canonicalize(p).ok()).collect();
        for arg in args {
            let path = Path::new(arg);
            if !path.is_absolute() { continue; }
            // The same answer whether it exists or not, so nobody can feel around in there.
            let leads = crate::background::sandbox::settled(path);
            if !leads.starts_with(&own) && crate::background::sandbox::in_secrets(&self.home, &leads) {
                return Err(Failure::bad("The sandbox cannot read a path in a protected folder."));
            }
            let script_suffix = path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e,
                "py" | "pyw" | "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "sh" | "bash" | "zsh" | "rb" | "pl" | "php" | "lua" | "r" | "R" | "ps1" | "jar"));
            if !fs::metadata(path).is_ok_and(|m| m.is_file() &&
                (interpreter || script_suffix || m.permissions().mode() & 0o111 != 0)) {
                continue;
            }
            let Ok(file) = fs::canonicalize(path) else { continue };
            if crate::background::sandbox::overlaps_secrets(&self.home, &file) {
                return Err(Failure::bad("The sandbox cannot read a path in a protected folder."));
            }
            if canonical_executable.as_ref() == Some(&file) || roots.iter().any(|root| file.starts_with(root)) {
                continue;
            }
            let Some(folder) = file.parent() else { continue };
            if agent_read_paths(&self.home, &[folder.to_path_buf()]).is_err() {
                return Err(Failure::bad("The sandbox cannot read this script. Put it in its own folder outside protected folders."));
            }
            let folder = crate::secret_refs::redact(&folder.to_string_lossy(), &self.vault_redactions());
            return Err(Failure::bad(format!("The sandbox cannot read the script in {folder:?}. Include that absolute folder in `sandboxPaths` to ask the operator for read-only access.")));
        }
        Ok(())
    }
}

fn profile(
    home: &Path,
    work: &Path,
    executable: &Path,
    allowed: &[PathBuf],
    runtime: &[Grant],
    from_agent: bool,
) -> Result<String> {
    let rule = path_rule("subpath", work);
    let system: String = SYSTEM_READ.iter().map(|p| path_rule("subpath", Path::new(p))).collect();
    let mut profile = format!(
        "(version 1)(deny default)(allow process*)(allow sysctl-read)(allow mach-lookup)\
         (allow network*)(allow file-read-metadata)\
         (allow file-read* (literal \"/\"){system}(literal \"/dev/null\"){rule})\
         (allow file-write* {rule}(literal \"/dev/null\"))"
    );
    let executable = fs::canonicalize(executable)
        .map_err(|_| Failure::unavailable("The server executable disappeared."))?;
    profile.push_str(&format!(
        "(allow file-read* {})",
        path_rule("literal", &executable)
    ));
    if from_agent && agent_read_paths(home, allowed)?.as_slice() != allowed {
        return Err(Failure::bad("A sandbox folder has moved. Update the server and ask the operator to approve it again."));
    }
    for path in allowed {
        // Agent proposals approved the resolved path, not whatever a link might point to later.
        let path = if from_agent { path.clone() } else {
            fs::canonicalize(path).map_err(|_| Failure::bad("A sandbox path does not exist."))?
        };
        profile.push_str(&format!("(allow file-read* {})", path_rule("subpath", &path)));
    }
    for grant in runtime {
        // Only folders that exist: the caches are created before launch, everything else is read-only
        // and optional. A path that cannot be resolved grants nothing.
        let Ok(path) = fs::canonicalize(&grant.path) else {
            continue;
        };
        let operation = if grant.write { "file*" } else { "file-read*" };
        let kind = if grant.exact { "literal" } else { "subpath" };
        profile.push_str(&format!("(allow {operation} {})", path_rule(kind, &path)));
    }
    for relative in [
        ".ssh",
        ".aws",
        ".codex",
        ".config/opencode",
        ".local/share/opencode",
        "Library/Keychains",
    ] {
        let denied = home.join(relative);
        profile.push_str(&format!(
            "(deny file-read* file-write* {})",
            path_rule("subpath", &denied)
        ));
    }
    if let Ok(items) = fs::read_dir(home) {
        for item in items
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".claude"))
        {
            profile.push_str(&format!(
                "(deny file-read* file-write* {})",
                path_rule("subpath", &item.path())
            ));
        }
    }
    // State frequently sits under .claude. Only the dedicated child workspace is
    // reopened after the credential-directory deny rules.
    profile.push_str(&format!("(allow file-read* file-write* {rule})"));
    Ok(profile)
}

/// What to tell the operator when the server never answered `initialize`.
pub(super) fn init_failure(command: &str, last: &str, home: &Path) -> String {
    let lower = last.to_ascii_lowercase();
    let denied = ["operation not permitted", "eperm", "permission denied", "eacces"].iter().any(|w| lower.contains(w));
    let writes = ["write ", "writing", "mkdir", "could not create", "cannot create", "rename ", "unlink ", "read-only file system"]
        .iter().any(|w| lower.contains(w));
    let opens = ["can't open", "cannot open", "could not open", "unable to open", "cannot find module"]
        .iter().any(|w| lower.contains(w));
    let reads = (opens && !writes) || ["read ", "reading", "readdir", "scandir", "stat ", "no such file"]
        .iter().any(|w| lower.contains(w));
    let hint = match (denied, reads, writes) {
        (true, false, true) => "The sandbox blocks it from writing there. Sandbox paths are read-only. Use the server's own working folder for writes; only turn the sandbox off if you trust the server and it must write elsewhere.",
        (_, true, false) => "If the sandbox blocks the server from reading a folder, add it under Sandbox paths.",
        _ => "Start with Sandbox paths for any folder the server needs to read. If it was trying to write instead, use the server's own working folder: Sandbox paths are read-only.",
    };
    let mut message = format!("Could not initialize {command}. {hint}");
    if !last.is_empty() {
        let home = home.to_string_lossy();
        let last = if home.len() > 1 { last.replace(&*home, "~") } else { last.to_string() };
        message.push_str(&format!(" Last output: {last}"));
    }
    message
}

#[cfg(test)]
pub(super) fn profile_for_test(home: &Path, work: &Path, executable: &Path, runtime: &[Grant]) -> String {
    profile(home, work, executable, &[], runtime, false).unwrap()
}

async fn tools(
    peer: &Peer<RoleClient>,
    record: &Record,
    secrets: &[Secret],
) -> Result<Vec<CatalogEntry>> {
    let server = &record.definition.name;
    let mut cursor = None;
    let mut entries = Vec::new();
    let mut names = std::collections::HashSet::new();
    for _ in 0..12 {
        let response = peer
            .list_tools(
                cursor
                    .take()
                    .map(|c| PaginatedRequestParams::default().with_cursor(Some(c))),
            )
            .await
            .map_err(|error| {
                super::remote::request_failure(
                    record,
                    error,
                    "The server did not return a valid tool list.",
                )
            })?;
        for tool in response.tools {
            let mut item = serde_json::to_value(tool)
                .map_err(|_| Failure::unavailable("Invalid tool definition."))?;
            crate::secret_refs::redact_gateway_value(&mut item, secrets);
            let Some(name) = item["name"].as_str().filter(|n| {
                !n.is_empty()
                    && n.len() <= 64
                    && n.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            }) else {
                continue;
            };
            if !names.insert(name.to_string()) || !item["inputSchema"].is_object() {
                continue;
            }
            entries.push(CatalogEntry {
                id: format!("{server}.{name}"),
                server: server.to_string(),
                name: name.to_string(),
                description: item["description"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(4096)
                    .collect(),
                input_schema: item["inputSchema"].clone(),
                group: "downstream".into(),
                read_only: item["annotations"]["readOnlyHint"]
                    .as_bool()
                    .unwrap_or(false),
                destructive: item["annotations"]["destructiveHint"].as_bool(),
            });
            if entries.len() == MAX_TOOLS {
                return Ok(entries);
            }
        }
        cursor = response.next_cursor;
        if cursor.is_none() {
            return Ok(entries);
        }
    }
    Err(Failure::unavailable("Too many pages in the tool list."))
}

impl Gateway {
    fn pending<'a>(&'a self, record: &'a Record) -> Result<Pending<'a>> {
        let token = CancellationToken::new();
        let name = &record.definition.name;
        let mut state = self.state.lock().unwrap();
        let current = state
            .config
            .servers
            .iter()
            .find(|r| &r.definition.name == name)
            .ok_or_else(|| Failure::unavailable("The server was removed."))?;
        if !current.enabled {
            return Err(Failure::new(
                "server_disabled",
                "The operator disabled this server.",
            ));
        }
        if current.consent.definition_hash != record.consent.definition_hash {
            return Err(Failure::unavailable("The server configuration changed."));
        }
        state.starting.insert(
            name.clone(),
            (record.definition.has_credentials(), token.clone()),
        );
        Ok(Pending {
            gateway: self,
            name,
            token,
        })
    }

    fn startup_lock(&self, name: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.startup.lock().unwrap();
        locks.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = locks.get(name).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(name.into(), Arc::downgrade(&lock));
        lock
    }

    async fn permit(&self) -> Result<OwnedSemaphorePermit> {
        if let Ok(permit) = self.slots.clone().try_acquire_owned() {
            return Ok(permit);
        }
        let oldest = self
            .state
            .lock()
            .unwrap()
            .running
            .values()
            .filter_map(|r| r.deadline(Duration::ZERO).map(|at| (at, r.clone())))
            .min_by_key(|(at, _)| *at);
        if let Some((_, connection)) = oldest {
            connection.expire(Duration::ZERO);
        }
        tokio::time::timeout(Duration::from_secs(2), self.slots.clone().acquire_owned())
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .ok_or_else(|| Failure::unavailable("All gateway process slots are in use."))
    }

    async fn launch(
        &self,
        record: &Record,
        access: &(impl VaultAccess + ?Sized),
        token: &CancellationToken,
    ) -> Result<Started> {
        self.check_before_launch(record)?;
        let definition = &record.definition;
        let access = &self.bound(record, access);
        if let Transport::Remote { url, auth } = &definition.transport {
            let (tx, changes) = mpsc::channel(1);
            let oauth = self.oauth_secrets(record)?;
            let (service, secrets) =
                super::remote::connect(url, auth, access, ListChanges(tx), token.clone(), oauth)
                    .await?;
            let mut redactions = access.redactions();
            redactions.extend(self.oauth_redactions());
            redactions.extend(secrets.iter().cloned());
            let tools = tools(service.peer(), record, &redactions).await?;
            return Ok(Started {
                child: None,
                service,
                changes,
                secrets,
                tools,
            });
        }
        let mut injected = Vec::new();
        for item in &definition.env_refs {
            injected.push((item.name.clone(), access.secret(&item.vault_ref)?));
        }
        let mut redactions = access.redactions();
        redactions.extend(self.oauth_redactions());
        redactions.extend(injected.iter().cloned());
        let secrets = Arc::new(injected.clone());
        let work = self.dir.join("gateway-work").join(&definition.name);
        fs::create_dir_all(&work)
            .map_err(|_| Failure::unavailable("Could not create a server working directory."))?;
        let canonical_work = fs::canonicalize(&work)
            .map_err(|_| Failure::unavailable("Could not open the server working directory."))?;
        if canonical_work
            != fs::canonicalize(&self.dir)
                .map_err(|_| Failure::unavailable("Could not open gateway state."))?
                .join("gateway-work")
                .join(&definition.name)
        {
            return Err(Failure::unavailable(
                "The server working directory must be inside gateway state.",
            ));
        }
        let work = canonical_work;
        let Transport::Stdio { command, args } = &definition.transport else {
            unreachable!("remote connections use HTTP");
        };
        let (executable, path) = executable(command, &self.home)
            .await
            .ok_or_else(|| Failure::unavailable(format!("Could not find {command}.")))?;
        let configured: Vec<_> = injected.iter().map(|(k, v)| (k.clone(), v.to_string())).collect();
        let mut runtime = runtime_setup(
            &self.home,
            &self.dir.join("sandbox-runtimes"),
            &work,
            &runtime_names(command, &executable, args),
            &configured,
        );
        if !definition.sandbox.enabled {
            // Outside the sandbox the runner uses its normal folders.
            runtime = Runtime::default();
        }
        let grants = runtime.grants;
        for grant in grants.iter().filter(|g| g.write) {
            // A first run has no cache yet, and the sandboxed child may not create its parent.
            let _ = fs::create_dir_all(&grant.path);
        }
        let sandbox = Path::new("/usr/bin/sandbox-exec");
        let mut child_command = if definition.sandbox.enabled {
            if !sandbox.is_file() {
                (self.emit)(
                    "muya://gateway-sandbox-unavailable",
                    json!({"server":definition.name}),
                );
                return Err(Failure::unavailable("The system sandbox is unavailable."));
            }
            let mut cmd = Command::new(sandbox);
            cmd.arg("-p")
                .arg(profile(
                    &self.home,
                    &work,
                    &executable,
                    &definition.sandbox.paths,
                    &grants,
                    record.added_by.is_some(),
                )?)
                .arg(executable);
            cmd
        } else {
            Command::new(executable)
        };
        child_command
            .args(args)
            .current_dir(&work)
            .env_clear()
            .env("PATH", path)
            .env("HOME", &self.home)
            .env("LANG", "en_US.UTF-8")
            .env("TMPDIR", &work)
            .envs(runtime.env.iter().map(|(k, v)| (k, v.as_str())))
            .envs(injected.iter().map(|(key, value)| (key, value.as_str())))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        let child = {
            let _state = self.state.lock().unwrap();
            if token.is_cancelled() {
                return Err(Failure::unavailable("The server was stopped."));
            }
            if !definition.env_refs.is_empty() && !access.unlocked() {
                return Err(Failure::new("vault_locked", "The Password Store is locked: the user has to unlock it in Muya."));
            }
            child_command
                .spawn()
                .map_err(|e| Failure::unavailable(format!("Could not start {command}: {}.", e.kind())))?
        };
        let mut child = ChildGroup {
            pid: child
                .id()
                .ok_or_else(|| Failure::unavailable("The server exited."))?,
            child,
        };
        let stderr = child.child.stderr.take().map(StderrTail::new);
        let read = child
            .child
            .stdout
            .take()
            .ok_or_else(|| Failure::unavailable("The server has no stdout."))?;
        let write = child
            .child
            .stdin
            .take()
            .ok_or_else(|| Failure::unavailable("The server has no stdin."))?;
        let (tx, changes) = mpsc::channel(1);
        let transport = AsyncRwTransport::new_client(read, write).with_max_line_length(FRAME_LIMIT);
        let service = ListChanges(tx)
            .serve_with_ct(transport, token.clone())
            .await;
        let service = match service {
            Ok(service) => service,
            Err(_) => {
                drop(child);
                let last = match stderr {
                    Some(tail) => stderr_summary(&tail.finish().await, &redactions),
                    None => String::new(),
                };
                return Err(Failure::unavailable(init_failure(command, &last, &self.home)));
            }
        };
        let tools = tools(service.peer(), record, &redactions).await?;
        Ok(Started {
            child: Some(child),
            service,
            changes,
            secrets,
            tools,
        })
    }

    pub async fn discover(
        self: &Arc<Self>,
        name: &str,
        access: &(impl VaultAccess + ?Sized),
    ) -> Result<()> {
        self.prepared(name).await?;
        self.discover_ready(name, access).await
    }

    pub(super) async fn discover_ready(
        self: &Arc<Self>,
        name: &str,
        access: &(impl VaultAccess + ?Sized),
    ) -> Result<()> {
        let startup = self.startup_lock(name);
        let _start = startup.lock().await;
        let record = self.record(name)?;
        if self.state.lock().unwrap().running.contains_key(name) {
            return Ok(());
        }
        let pending = self.pending(&record)?;
        let _slot = self.permit().await?;
        let started = self
            .boot(&record, access, &pending.token)
            .await
            .map_err(|error| {
                if error.kind == "auth_required"
                    && super::oauth::is_oauth(&record)
                    && !pending.token.is_cancelled()
                {
                    self.oauth_schedule(record.clone(), true);
                }
                error
            })?;
        // This is the explicit operator discovery. No child survives the RPC.
        self.replace_tools(&record, started.tools)
    }

    async fn boot(
        &self,
        record: &Record,
        access: &(impl VaultAccess + ?Sized),
        token: &CancellationToken,
    ) -> Result<Started> {
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(Failure::unavailable("The server was stopped.")),
            result = tokio::time::timeout(START_TIMEOUT, self.launch(record, access, token)) =>
                result.unwrap_or_else(|_| Err(Failure::new("timeout", "The server did not start in time."))),
        }
    }

    async fn checkout(
        self: &Arc<Self>,
        name: &str,
        access: &(impl VaultAccess + ?Sized),
    ) -> Result<Lease> {
        if let Some(known) = self
            .state
            .lock()
            .unwrap()
            .running
            .get(name)
            .and_then(Connection::lease)
        {
            return Ok(known);
        }
        // Before the lock: other servers do not wait for it.
        self.prepared(name).await?;
        let startup = self.startup_lock(name);
        let _start = startup.lock().await;
        let record = self.record(name)?;
        {
            let mut state = self.state.lock().unwrap();
            if let Some(existing) = state.running.get(name).and_then(Connection::lease) {
                return Ok(existing);
            }
            let crashes = state.crashes.entry(name.into()).or_default();
            if crashes.len() >= 3 {
                return Err(Failure::unavailable(
                    "The server stopped after three crashes. Enable it again to retry.",
                ));
            }
            crashes.retain(|at| at.elapsed() < super::CRASH_WINDOW);
            let delay = match crashes.len() {
                1 => 1,
                2 => 5,
                _ => 0,
            };
            if crashes
                .back()
                .is_some_and(|at| at.elapsed() < Duration::from_secs(delay))
            {
                return Err(Failure::unavailable(
                    "The server is restarting after a failure. Try again shortly.",
                ));
            }
        }
        let pending = self.pending(&record)?;
        let slot = self.permit().await?;
        let started = match self.boot(&record, access, &pending.token).await {
            Ok(started) => started,
            Err(error) => {
                if error.kind == "auth_required"
                    && super::oauth::is_oauth(&record)
                    && !pending.token.is_cancelled()
                {
                    self.oauth_schedule(record.clone(), true);
                }
                if !matches!(
                    error.kind,
                    "vault_locked" | "auth_required" | "auth_expired" | "egress_blocked"
                ) && !pending.token.is_cancelled()
                {
                    self.failed(name, &record.consent.definition_hash);
                }
                return Err(error);
            }
        };
        self.replace_tools(&record, started.tools.clone())?;
        let connection = Arc::new(Connection {
            peer: started.service.peer().clone(),
            cancel: pending.token.clone(),
            secrets: started.secrets.clone(),
            activity: Mutex::new(Activity {
                calls: 0,
                last: Instant::now(),
                closed: false,
            }),
            wakeup: Notify::new(),
        });
        let lease = connection
            .lease()
            .ok_or_else(|| Failure::unavailable("The server was stopped."))?;
        {
            let mut state = self.state.lock().unwrap();
            if connection.cancel.is_cancelled()
                || !state.config.servers.iter().any(|r| {
                    r.enabled
                        && r.definition.name == name
                        && r.consent.definition_hash == record.consent.definition_hash
                })
            {
                return Err(Failure::unavailable("The server configuration changed."));
            }
            state.running.insert(name.into(), connection.clone());
        }
        drop(pending);
        tokio::spawn(self.clone().watch(record, connection, started, slot));
        Ok(lease)
    }

    async fn watch(
        self: Arc<Self>,
        record: Record,
        connection: Arc<Connection>,
        started: Started,
        _slot: OwnedSemaphorePermit,
    ) {
        let Started {
            mut child,
            service,
            mut changes,
            ..
        } = started;
        let stopped = service.waiting();
        tokio::pin!(stopped);
        let crashed = loop {
            let deadline = connection.deadline(self.idle);
            tokio::select! {
                biased;
                _ = connection.cancel.cancelled() => break false,
                _ = async {
                    match child.as_mut() {
                        Some(child) => { let _ = child.child.wait().await; }
                        None => pending().await,
                    }
                } => break !connection.cancel.is_cancelled(),
                _ = &mut stopped => break !connection.cancel.is_cancelled(),
                _ = async { match deadline {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => pending().await,
                }} => if connection.expire(self.idle) { break false; },
                _ = connection.wakeup.notified() => {},
                Some(()) = changes.recv() => {
                    let mut redactions = self.vault_redactions();
                    redactions.extend(connection.secrets.iter().cloned());
                    let refresh = tokio::time::timeout(START_TIMEOUT, tools(&connection.peer, &record, &redactions));
                    tokio::select! {
                        _ = connection.cancel.cancelled() => break false,
                        result = refresh => match result {
                            Ok(Ok(tools)) => { let _ = self.replace_tools(&record, tools); },
                            Ok(Err(error)) if error.kind == "auth_required" && super::oauth::is_oauth(&record) =>
                                self.oauth_schedule(record.clone(), true),
                            _ => {}
                        },
                    }
                },
            }
        };
        connection.cancel.cancel();
        drop(child);
        let name = &record.definition.name;
        {
            let mut state = self.state.lock().unwrap();
            if state
                .running
                .get(name)
                .is_some_and(|r| Arc::ptr_eq(&connection, r))
            {
                state.running.remove(name);
            }
            if let Some(draining) = state.draining.get_mut(name) {
                draining.retain(|entry| {
                    entry
                        .upgrade()
                        .is_some_and(|item| !Arc::ptr_eq(&connection, &item))
                });
                if draining.is_empty() {
                    state.draining.remove(name);
                }
            }
        }
        if crashed {
            self.failed(name, &record.consent.definition_hash);
        }
    }

    fn retire(&self, name: &str, connection: &Arc<Connection>) {
        let mut state = self.state.lock().unwrap();
        if state
            .running
            .get(name)
            .is_some_and(|active| Arc::ptr_eq(active, connection))
        {
            state.running.remove(name);
        }
        connection.cancel.cancel();
    }

    pub async fn client_tools(
        self: &Arc<Self>,
        name: &str,
        access: &(impl VaultAccess + ?Sized),
    ) -> Result<Value> {
        let record = self.record(name)?;
        if !record.client_relay {
            return Err(Failure::unavailable(
                "This server is not registered as a client relay.",
            ));
        }
        if record.tools.is_empty() {
            self.discover(name, access).await?;
        }
        let record = self.record(name)?;
        if !record.client_relay {
            return Err(Failure::unavailable(
                "This server is not registered as a client relay.",
            ));
        }
        let policies = self.state.lock().unwrap().policies.clone();
        let tools: Vec<_> = policy::exposed(&record, &policies).iter().map(|tool| {
            let mut value = json!({"name":tool.name,"description":tool.description,"inputSchema":tool.input_schema});
            if tool.read_only { value["annotations"]["readOnlyHint"] = json!(true); }
            if let Some(destructive) = tool.destructive { value["annotations"]["destructiveHint"] = json!(destructive); }
            value
        }).collect();
        Ok(json!({"tools":tools}))
    }

    pub async fn run(
        self: &Arc<Self>,
        id: &str,
        arguments: &Value,
        access: &(impl VaultAccess + ?Sized),
        client_relay: bool,
    ) -> Result<Value> {
        self.run_audited(id, arguments, access, client_relay, "").await.result
    }

    /// `run`, also saying which tool the call resolved to and what the operator's policy decided, for the audit.
    pub async fn run_audited(
        self: &Arc<Self>,
        id: &str,
        arguments: &Value,
        access: &(impl VaultAccess + ?Sized),
        client_relay: bool,
        session: &str,
    ) -> Audited {
        self.run_for(id, arguments, access, client_relay, session, None).await
    }

    pub(crate) async fn run_for(
        self: &Arc<Self>, id: &str, arguments: &Value, access: &(impl VaultAccess + ?Sized),
        client_relay: bool, session: &str, background: Option<BackgroundCall<'_>>,
    ) -> Audited {
        if let Some(audited) = self.followed(id, session, access).await {
            return audited;
        }
        let mut meta = Meta { canonical: None, decision: "allow" };
        let result = self.run_inner(id, arguments, access, client_relay, session, background, &mut meta).await;
        Audited { result, canonical: meta.canonical, decision: meta.decision, id: None }
    }

    async fn run_inner(
        self: &Arc<Self>, id: &str, arguments: &Value, access: &(impl VaultAccess + ?Sized),
        client_relay: bool, session: &str, background: Option<BackgroundCall<'_>>, meta: &mut Meta,
    ) -> Result<Value> {
        let (asked, asked_id) = (Instant::now(), id);
        let read_only = background.is_some_and(|(_, g)| g.files == crate::background::roles::Files::Read);
        let id = parse_id(id).ok_or_else(|| Failure::bad("Use the id exactly as search_tools gave it."))?;
        let (ToolId::Server(server, _) | ToolId::Inner(server, _)) = id else {
            return Err(Failure::bad("Use a connected server's tool id."));
        };
        let record = self.record(server)?;
        let check = |meta: &mut Meta| {
            let ready = Self::prepare_run(&self.state.lock().unwrap(), &record, id, arguments, client_relay, read_only, meta)?;
            if let Some(ready) = &ready { arguments_for(&ready.tool, &ready.arguments)?; }
            Ok::<_, Failure>(ready)
        };
        let proposed = check(meta)?;
        Self::require_unlocked(&record, access)?;
        let mut lease = None;
        let ready = match proposed {
            Some(ready) if ready.ask => ready,
            _ => {
                // A cold gateway may have changed tools. Use the refreshed tools/list before sending.
                lease = Some(self.call_lease(&record, access).await?);
                check(meta)?.ok_or_else(|| Failure::new("not_found", "The requested tool is unavailable."))?
            }
        };
        if ready.ask {
            let inner = ready.inner.as_ref().map(|(id, args)| (id.as_str(), args));
            if let Err(error) = self.await_approval(server, &ready.tool.name, ready.alias.as_deref(), &ready.arguments, session, inner).await {
                meta.decision = "deny";
                return Err(error);
            }
            if check(meta)?.as_ref() != Some(&ready) {
                meta.decision = "deny";
                return Err(settings_changed());
            }
            meta.decision = "approved";
        }
        let lease = match lease {
            Some(lease) => lease,
            None => {
                let lease = self.call_lease(&record, access).await?;
                if check(meta)?.as_ref() != Some(&ready) {
                    meta.decision = "deny";
                    return Err(settings_changed());
                }
                lease
            }
        };
        let request = Self::sending(&record, &ready, &lease, background)?;
        let mut redactions = access.redactions();
        // An alias is named by its real tool.
        let shown = if matches!(id, ToolId::Server(..)) { format!("{server}.{}", ready.tool.name) } else { asked_id.to_owned() };
        let gateway = self.clone();
        let work = async move {
            // It holds the lease, so the server is not stopped as unused.
            let value = gateway.send_call(&record, &lease, request, super::calls::CALL_LIMIT).await?;
            redactions.extend(gateway.call_redactions(&lease));
            bounded_result(value, &redactions)
        };
        let value = self.follow(work, session, &shown, meta.canonical.clone(), asked).await?;
        // A secret that was stored since the call started is hidden too.
        bounded_result(value, &access.redactions())
    }

    fn prepare_run(state: &super::State, record: &Record, id: ToolId<'_>, arguments: &Value, client_relay: bool, read_only: bool, meta: &mut Meta) -> Result<Option<Prepared>> {
        let current = current(state, record)?;
        let server = &current.definition.name;
        if current.client_relay != client_relay {
            return Err(Failure::unavailable("The requested server belongs to another client."));
        }
        if read_only && !nested::reads(current, state, id) {
            meta.decision = "deny";
            return Err(Failure::new("tool_disabled", "This agent can only read. For an inner tool marked read-only, search for it first."));
        }
        let (requested, wrapped) = match id {
            ToolId::Inner(_, inner) => {
                let pair = nested::pair(&current.tools).filter(|_| nested::active(current))
                    .ok_or_else(|| Failure::unavailable("Inner search is not enabled for this gateway."))?;
                if !arguments.is_object() {
                    return Err(Failure::bad("Inner tool arguments must be an object."));
                }
                (pair.run.name, json!({(pair.run.field):inner, (pair.arguments):arguments}))
            }
            ToolId::Server(_, tool) => (tool.to_owned(), arguments.clone()),
            ToolId::Muya(_) => unreachable!(),
        };
        let Some(plan) = policy::plan(current, &state.policies, &requested) else { return Ok(None); };
        meta.canonical = Some(plan.tool.name.clone());
        let mut ready = prepare(server, &requested, plan, &wrapped).inspect_err(|_| meta.decision = "deny")?;
        let enforce = current.search_inside || policy::inner(current, &state.policies).is_some_and(|r| !r.is_empty());
        if nested::run_name(&ready.tool.name) {
            let declared = nested::pair(&current.tools).filter(|p| p.run.name == ready.tool.name).map(|p| p.run.field.to_string());
            let inner = if enforce {
                // All recognised id fields must agree, even when a downstream accepts several spellings.
                let inner = nested::inner_id(&ready.arguments, declared.as_deref()).inspect_err(|_| meta.decision = "deny")?;
                ready.ask = nested::gate(current, state, ready.ask, inner).inspect_err(|_| meta.decision = "deny")?;
                Some(inner)
            } else if ready.ask && nested::pair(&current.tools).is_some_and(|pair| pair.run.name == ready.tool.name) {
                nested::inner_id(&ready.arguments, None).ok()
            } else {
                None
            };
            ready.inner = inner.map(|id| (id.to_string(), nested::inner_arguments(&ready.arguments)));
        }
        Ok(Some(ready))
    }

    pub(super) async fn nested_metadata(
        self: &Arc<Self>, record: &Record, pair: &nested::Pair, describe: bool,
        arguments: &Value, access: &impl VaultAccess, session: &str, background: Option<BackgroundCall<'_>>,
    ) -> Result<(Value, Vec<Secret>)> {
        let only_reads = background.is_some_and(|(_, g)| g.files == crate::background::roles::Files::Read);
        let server = &record.definition.name;
        let endpoint = if describe { pair.describe.as_ref().unwrap() } else { &pair.search };
        let check = || {
            let state = self.state.lock().unwrap();
            let current = current(&state, record)?;
            if !nested::active(current) || nested::pair(&current.tools).as_ref() != Some(pair) {
                return Err(Failure::unavailable("The nested gateway settings changed."));
            }
            let plan = policy::plan(current, &state.policies, &endpoint.name)
                .ok_or_else(|| Failure::new("not_found", "The requested tool is unavailable."))?;
            drop(state);
            let ready = prepare(server, &endpoint.name, plan, arguments)?;
            arguments_for(&ready.tool, &ready.arguments)?;
            if only_reads && !ready.tool.read_only {
                return Err(Failure::new("tool_disabled", "This agent can only read, and this gateway's own tool is not marked as only reading."));
            }
            if ready.ask && !describe {
                return Err(Failure::new("approval_denied", "The inner search tool needs approval."));
            }
            Ok(ready)
        };
        check()?;
        let lease = self.call_lease(record, access).await?;
        let ready = check()?;
        if ready.ask {
            self.await_approval(server, &ready.tool.name, ready.alias.as_deref(), &ready.arguments, session, None).await?;
            if check()? != ready {
                return Err(Failure::new("approval_denied", "The tool's settings changed while the operator was asked. Try again."));
            }
        }
        let request = Self::sending(record, &ready, &lease, background)?;
        let value = self.send_call(record, &lease, request, METADATA_TIMEOUT).await?;
        let mut secrets = access.redactions();
        secrets.extend(self.call_redactions(&lease));
        if value.to_string().len() > super::OUTPUT_LIMIT {
            return Err(Failure::new("output_truncated", "The tool response exceeded 256 KiB."));
        }
        Ok((value, secrets))
    }

    fn require_unlocked(record: &Record, access: &(impl VaultAccess + ?Sized)) -> Result<()> {
        if record.definition.has_credentials() && !access.unlocked() {
            return Err(Failure::new("vault_locked", "The Password Store is locked: the user has to unlock it in Muya."));
        }
        Ok(())
    }

    async fn call_lease(self: &Arc<Self>, record: &Record, access: &(impl VaultAccess + ?Sized)) -> Result<Lease> {
        Self::require_unlocked(record, access)?;
        let server = &record.definition.name;
        let lease = self.checkout(server, access).await?;
        if super::remote::credentials_current(record, &self.bound(record, access), &lease.0.secrets) {
            return Ok(lease);
        }
        self.retire(server, &lease.0);
        drop(lease);
        // The server was already sent a credential, so this call is not one that was refused before anything was sent.
        self.checkout(server, access).await.map_err(|e| match e.kind {
            "vault_locked" => Failure::unavailable("The Password Store was locked during the call. Unlock it and try again."),
            _ => e,
        })
    }

    /// The request of a call for which every check has passed: it is sent next.
    fn sending(current: &Record, ready: &Prepared, lease: &Lease, background: Option<BackgroundCall<'_>>) -> Result<CallToolRequestParams> {
        let args = arguments_for(&ready.tool, &ready.arguments)?;
        if let Some((manager, guest)) = background.filter(|_| !lease.0.cancel.is_cancelled() && !lease.0.peer.is_transport_closed()) {
            crate::broker::blocking(|| manager.used_server(&guest.id, &current.definition.name));
        }
        Ok(CallToolRequestParams::new(ready.tool.name.clone()).with_arguments(args))
    }

    /// What a reply must not show besides the secrets of the vault.
    fn call_redactions(&self, lease: &Lease) -> Vec<Secret> {
        self.oauth_redactions().into_iter().chain(lease.0.secrets.iter().cloned()).collect()
    }

    async fn send_call(self: &Arc<Self>, current: &Record, lease: &Lease, request: CallToolRequestParams, limit: Duration) -> Result<Value> {
        let server = &current.definition.name;
        let reply = lease.0.peer.call_tool(request);
        let output = tokio::select! {
            biased;
            _ = lease.0.cancel.cancelled() => return Err(Failure::unavailable("The server was stopped.")),
            result = tokio::time::timeout(limit, reply) => match result {
                Ok(Ok(output)) => output,
                Ok(Err(error)) => {
                    if super::remote::session_expired(&error) {
                        self.retire(server, &lease.0);
                    }
                    let failure = super::remote::request_failure(&current, error, "The server failed to return a tool result.");
                    if failure.kind == "auth_required" && super::oauth::is_oauth(&current) {
                        self.retire(server, &lease.0);
                        self.oauth_schedule(current.clone(), true);
                    }
                    return Err(failure);
                },
                Err(_) => return Err(Failure::new("timeout", "The tool call timed out.")),
            },
        };
        self.state
            .lock()
            .unwrap()
            .last_call
            .insert(server.clone(), chrono::Utc::now().to_rfc3339());
        serde_json::to_value(output).map_err(|_| Failure::unavailable("Invalid tool response."))
    }
}

#[derive(PartialEq)]
struct Prepared {
    tool: CatalogEntry,
    alias: Option<String>,
    arguments: Value,
    ask: bool,
    inner: Option<(String, Value)>,
}

fn prepare(server: &str, requested: &str, plan: policy::Plan, arguments: &Value) -> Result<Prepared> {
    if !plan.enabled {
        return Err(Gateway::disabled(server, requested));
    }
    let arguments = policy::merge_defaults(arguments, &plan.defaults);
    Ok(Prepared { tool: plan.tool, alias: plan.alias, arguments, ask: plan.ask, inner: None })
}

fn current<'a>(state: &'a super::State, record: &Record) -> Result<&'a Record> {
    state.config.servers.iter().find(|r| r.definition.name == record.definition.name && r.enabled && !r.pending()
        && r.consent.definition_hash == record.consent.definition_hash && r.consent.at == record.consent.at)
        .ok_or_else(|| Failure::unavailable("The server configuration changed."))
}

fn settings_changed() -> Failure {
    Failure::new("approval_denied", "The tool's settings changed while the operator was asked. Try again.")
}

#[cfg(test)]
#[test]
fn both_nested_routes_run_the_same_inner_policy_gate() {
    use super::State;
    let record = nested::tests::record();
    let mut state = State::default();
    state.config.servers.push(record.clone());
    state.policies.servers.insert("hub".into(), policy::ServerPolicy {
        identity: policy::identity(&record.definition), ..Default::default()
    });
    state.policies.inner.entry("hub".into()).or_default().insert("tracker.get_issue".into(), policy::Mode::Off);
    for (id, args) in [
        ("hub::Tracker.Get_Issue", json!({})),
        ("hub.issue_execute_tool", json!({"toolName":"Tracker.Get_Issue","input":{}})),
    ] {
        let mut meta = Meta { canonical: None, decision: "allow" };
        let plan = Gateway::prepare_run(&state, &record, parse_id(id).unwrap(), &args, false, false, &mut meta);
        assert_eq!(plan.err().map(|e| e.kind), Some("tool_disabled"), "{id}");
        assert_eq!(meta.decision, "deny");
    }
}
