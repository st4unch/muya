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
use super::{fs, json, CancellationToken, CatalogEntry, Map, Path, PathBuf, Value};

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

fn profile(home: &Path, work: &Path, executable: &Path, allowed: &[PathBuf]) -> Result<String> {
    let rule = path_rule("subpath", work);
    let mut profile = format!(
        "(version 1)(deny default)(allow process*)(allow sysctl-read)(allow mach-lookup)\
         (allow network*)(allow file-read-metadata)\
         (allow file-read* (literal \"/\")(subpath \"/System\")(subpath \"/usr\")(subpath \"/bin\")(subpath \"/sbin\")(subpath \"/opt/homebrew\")\
          (subpath \"/Library/Apple\")(subpath \"/private/etc\")(subpath \"/private/var/db/dyld\")(literal \"/dev/null\"){rule})\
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
            "(deny file-read* {})",
            path_rule("subpath", &denied)
        ));
    }
    if let Ok(items) = fs::read_dir(home) {
        for item in items
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".claude"))
        {
            profile.push_str(&format!(
                "(deny file-read* {})",
                path_rule("subpath", &item.path())
            ));
        }
    }
    // State frequently sits under .claude. Only the dedicated child workspace is
    // reopened after the credential-directory deny rules.
    profile.push_str(&format!("(allow file-read* {rule})"));
    Ok(profile)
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
            .envs(injected.iter().map(|(key, value)| (key, value.as_str())))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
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
                .map_err(|_| Failure::unavailable(format!("Could not start {command}.")))?
        };
        let mut child = ChildGroup {
            pid: child
                .id()
                .ok_or_else(|| Failure::unavailable("The server exited."))?,
            child,
        };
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
            .await
            .map_err(|_| {
                Failure::unavailable(format!(
                    "Could not initialize {command}. Check its runtime and sandbox paths."
                ))
            })?;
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
        let tools: Vec<_> = record.tools.iter().map(|tool| {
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
        let (server, name) =
            muya_tool_catalog::split_id(id).ok_or_else(|| Failure::bad("Use a server.tool id."))?;
        let record = self.record(server)?;
        if record.client_relay != client_relay {
            return Err(Failure::unavailable(
                "The requested server belongs to another client.",
            ));
        }
        if record.definition.has_credentials() && !access.unlocked() {
            return Err(Failure::new("vault_locked", "Unlock the vault in Muya."));
        }
        if let Some(tool) = record.tools.iter().find(|t| t.id == id) {
            arguments_for(tool, arguments)?;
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
            .find(|t| t.id == id)
            .ok_or_else(|| Failure::new("not_found", "The requested tool is unavailable."))?;
        let args: Map<String, Value> = arguments_for(tool, arguments)?;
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
