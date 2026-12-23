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
    arguments_for, bounded_result, config::Transport, Failure, Gateway, Record, Result, Secret,
    VaultAccess, CALL_TIMEOUT,
};
use super::{approval, fs, json, policy, CancellationToken, CatalogEntry, Map, Path, PathBuf, Value};

/// What one `run` learned about the call, for the audit: the tool the name resolved to and the policy's decision
/// (`allow`, `approved` or `deny`).
pub struct Audited {
    pub result: Result<Value>,
    pub canonical: Option<String>,
    pub decision: &'static str,
}

struct Meta {
    canonical: Option<String>,
    decision: &'static str,
}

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

fn profile(
    home: &Path,
    work: &Path,
    executable: &Path,
    allowed: &[PathBuf],
    runtime: &[Grant],
) -> Result<String> {
    let rule = path_rule("subpath", work);
    let mut profile = format!(
        "(version 1)(deny default)(allow process*)(allow sysctl-read)(allow mach-lookup)\
         (allow network*)(allow file-read-metadata)\
         (allow file-read* (literal \"/\")(subpath \"/System\")(subpath \"/usr\")(subpath \"/bin\")(subpath \"/sbin\")(subpath \"/opt/homebrew\")\
          (subpath \"/Library/Apple\")(subpath \"/private/etc\")(subpath \"/private/var/db/dyld\")(subpath \"/private/var/db/timezone\")(literal \"/dev/null\"){rule})\
         (allow file-write* {rule}(literal \"/dev/null\"))"
    );
    let executable = fs::canonicalize(executable)
        .map_err(|_| Failure::unavailable("The server executable disappeared."))?;
    profile.push_str(&format!(
        "(allow file-read* {})",
        path_rule("literal", &executable)
    ));
    for dir in allowed {
        let path =
            fs::canonicalize(dir).map_err(|_| Failure::bad("A sandbox path does not exist."))?;
        profile.push_str(&format!(
            "(allow file-read* {})",
            path_rule("subpath", &path)
        ));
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

/// What to tell the operator when the server never answered `initialize`. A refused write cannot be fixed
/// by Sandbox paths (they are read-only), so that case points at turning the sandbox off instead.
pub(super) fn init_failure(command: &str, last: &str, home: &Path) -> String {
    let lower = last.to_ascii_lowercase();
    let denied = lower.contains("operation not permitted") || lower.contains("eperm") || lower.contains("permission denied");
    let reads = ["read ", "reading", "readdir", "scandir", "stat ", "no such file"]
        .iter()
        .any(|w| lower.contains(w));
    let mut message = if denied && !reads {
        format!(
            "Could not initialize {command}. The sandbox blocks it from writing there. Sandbox paths are read-only, so turn the sandbox off for this server if it must write outside its own folders."
        )
    } else {
        format!(
            "Could not initialize {command}. It may need a folder the sandbox blocks: add it under Sandbox paths or turn the sandbox off for this server."
        )
    };
    if !last.is_empty() {
        let home = home.to_string_lossy();
        let last = if home.len() > 1 { last.replace(&*home, "~") } else { last.to_string() };
        message.push_str(&format!(" Last output: {last}"));
    }
    message
}

#[cfg(test)]
pub(super) fn profile_for_test(home: &Path, work: &Path, executable: &Path, runtime: &[Grant]) -> String {
    profile(home, work, executable, &[], runtime).unwrap()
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
        let definition = &record.definition;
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
                return Err(Failure::new("vault_locked", "Unlock the vault in Muya."));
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
        let _start = self.startup.lock().await;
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
        let _start = self.startup.lock().await;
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
    /// `session` is the verified session that asked ("" when unknown); it is shown beside a pending approval.
    pub async fn run_audited(
        self: &Arc<Self>,
        id: &str,
        arguments: &Value,
        access: &(impl VaultAccess + ?Sized),
        client_relay: bool,
        session: &str,
    ) -> Audited {
        let mut meta = Meta { canonical: None, decision: "allow" };
        let result = self.run_inner(id, arguments, access, client_relay, session, &mut meta).await;
        Audited { result, canonical: meta.canonical, decision: meta.decision }
    }

    async fn run_inner(
        self: &Arc<Self>,
        id: &str,
        arguments: &Value,
        access: &(impl VaultAccess + ?Sized),
        client_relay: bool,
        session: &str,
        meta: &mut Meta,
    ) -> Result<Value> {
        let (server, requested) =
            muya_tool_catalog::split_id(id).ok_or_else(|| Failure::bad("Use a server.tool id."))?;
        let record = self.record(server)?;
        if record.client_relay != client_relay {
            return Err(Failure::unavailable(
                "The requested server belongs to another client.",
            ));
        }
        // The operator's policy is resolved first: an alias becomes the real tool before any check, and a
        // disabled tool is refused whichever name was used.
        let policies = self.state.lock().unwrap().policies.clone();
        let plan = policy::plan(&record, &policies, requested);
        if let Some(plan) = &plan {
            meta.canonical = Some(plan.tool.name.clone());
            if !plan.enabled {
                meta.decision = "deny";
                return Err(Self::disabled(server, requested));
            }
        }
        if record.definition.has_credentials() && !access.unlocked() {
            return Err(Failure::new("vault_locked", "Unlock the vault in Muya."));
        }
        let name = plan.as_ref().map_or(requested, |p| p.tool.name.as_str());
        let canonical_id = format!("{server}.{name}");
        let effective = match &plan {
            Some(plan) => policy::merge_defaults(arguments, &plan.defaults),
            None => arguments.clone(),
        };
        if let Some(plan) = &plan {
            arguments_for(&plan.tool, &effective)?;
        }
        if let Some(plan) = plan.as_ref().filter(|p| p.ask) {
            if let Err(error) = self.await_approval(server, &plan.tool.name, plan.alias.as_deref(), &effective, session).await {
                meta.decision = "deny";
                return Err(error);
            }
            // The approval covers this exact request. If the operator changed the tool's policy while it
            // waited, the call is not made.
            let record = self.record(server)?;
            let policies = self.state.lock().unwrap().policies.clone();
            match policy::plan(&record, &policies, requested) {
                Some(now) if now.enabled && now.tool.name == plan.tool.name
                    && approval::canonical(&policy::merge_defaults(arguments, &now.defaults)) == approval::canonical(&effective) => {}
                Some(now) if !now.enabled => {
                    meta.decision = "deny";
                    return Err(Self::disabled(server, requested));
                }
                _ => {
                    meta.decision = "deny";
                    return Err(Failure::new("approval_denied", "The tool's settings changed while the operator was asked. Try again."));
                }
            }
            meta.decision = "approved";
        }
        let mut lease = self.checkout(server, access).await?;
        if !super::remote::credentials_current(&record, access, &lease.0.secrets) {
            self.retire(server, &lease.0);
            drop(lease);
            lease = self.checkout(server, access).await?;
        }
        let current = self.record(server)?;
        if current.client_relay != client_relay {
            return Err(Failure::unavailable("The server ownership changed."));
        }
        let tool = current
            .tools
            .iter()
            .find(|t| t.id == canonical_id)
            .ok_or_else(|| Failure::new("not_found", "The requested tool is unavailable."))?;
        let args: Map<String, Value> = arguments_for(tool, &effective)?;
        let reply = lease
            .0
            .peer
            .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(args));
        let output = tokio::select! {
            biased;
            _ = lease.0.cancel.cancelled() => return Err(Failure::unavailable("The server was stopped.")),
            result = tokio::time::timeout(CALL_TIMEOUT, reply) => match result {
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
            .insert(server.into(), chrono::Utc::now().to_rfc3339());
        let value = serde_json::to_value(output)
            .map_err(|_| Failure::unavailable("Invalid tool response."))?;
        let mut redactions = access.redactions();
        redactions.extend(self.oauth_redactions());
        redactions.extend(lease.0.secrets.iter().cloned());
        bounded_result(value, &redactions)
    }
}
