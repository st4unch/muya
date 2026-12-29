//! Getting Pi onto this Mac, and signed in, when the operator asks for it on the Agents page.
//!
//! The install is a pinned `npm ci` from the lock file in `pi/`: every package is checked against its hash and no install script
//! runs. The sign-in is Pi's own "Sign in with ChatGPT"; Pi keeps the result in Muya's private folder, and Muya never passes it on.

use super::pi_node::{self, Fail, Found, Release};
use crate::fsutil::{atomic_write, atomic_write_mode};
use crate::schedules::{kill_group, login_env};
use crate::spawn::{pipe_cloexec, spawn_cloexec, wait_timeout, Stdio};
use serde_json::{json, Map, Value};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const VERSION: &str = "1.11.0";
const PACKAGE: &str = include_str!("pi/package.json");
const LOCK: &str = include_str!("pi/package-lock.json");
const GATE: &str = include_str!("pi/gate.js");
const SEARCH: &str = include_str!("pi/search.sh");
/// Leads Pi's requests to the model proxy; only for a run with a grant.
pub const MODEL_FETCH: &str = include_str!("pi/model_fetch.js");
const CLI: &str = "node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js";
const NO_NODE: &str = "Pi needs Node.js, which is no longer on this Mac. Press Install Node.js in the Pi row on the Agents page.";
const PROVIDER: &str = "openai";

/// Muya's own folder for Pi: the program, its settings and sign-in, its conversations.
#[derive(Debug, Clone)]
pub struct PiHome(PathBuf, #[cfg(test)] pub(super) Option<Vec<PathBuf>>);

impl PiHome {
    pub fn new(dir: &Path) -> Self {
        Self(dir.into(), #[cfg(test)] None)
    }

    fn app(&self) -> PathBuf {
        self.0.join(format!("app-{VERSION}"))
    }

    fn agent(&self) -> PathBuf {
        self.0.join("agent")
    }

    pub fn gate(&self) -> PathBuf {
        self.0.join("gate.js")
    }

    pub(super) fn root(&self) -> &Path {
        &self.0
    }

    /// The temporary folder of the agents' shell commands.
    pub(super) fn tmp(&self) -> PathBuf {
        self.0.join("tmp")
    }

    pub fn sessions(&self) -> PathBuf {
        self.0.join("sessions")
    }

    pub(super) fn cli(&self) -> PathBuf {
        self.app().join(CLI)
    }

    pub fn installed(&self) -> bool {
        self.app().join(CLI).is_file()
    }

    /// Whether Pi holds a ChatGPT sign-in. Only its kind is looked at.
    pub fn signed_in(&self) -> bool {
        let read = std::fs::read(self.agent().join("auth.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        read.is_some_and(|v| v[PROVIDER]["type"] == "oauth")
    }

    /// Whether Pi's own files already show a sign-in for `provider`, or (without one) a model of this name.
    pub(super) fn knows(&self, provider: Option<&str>, model: &str, base: &str) -> bool {
        let read = |name: &str| std::fs::read(self.agent().join(name)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default();
        let (auth, own) = (read("auth.json"), read("models.json"));
        match provider {
            Some(p) => auth[p].is_object() || own["providers"][p].is_object(),
            None => own["providers"].as_object().into_iter().flatten().filter(|(p, _)| !p.starts_with("muya-"))
                .flat_map(|(_, p)| p["models"].as_array().into_iter().flatten())
                .any(|m| m["id"] == model || m["id"] == base),
        }
    }

    /// The Node.js for Pi: one of the operator, else Muya's own. For an install, npm must be there too.
    fn node(&self, npm: bool) -> Option<Found> {
        let env = login_env();
        #[cfg(test)]
        let places = self.1.clone();
        #[cfg(not(test))]
        let places = None;
        let places = places.unwrap_or_else(|| pi_node::places(env, &dirs_next::home_dir().unwrap_or_default()));
        let path = env.get("PATH").map_or("", String::as_str);
        pi_node::find(places, &self.0, |node| !npm || pi_node::npm_for(node, path).is_some())
    }

    /// `node <cli.js>`, or why Pi cannot run.
    pub fn command(&self) -> Result<Vec<String>, String> {
        if !self.installed() {
            return Err("Pi is not installed. Install it on the Agents page first.".into());
        }
        let node = self.node(false).ok_or(NO_NODE)?.node;
        Ok(vec![node, self.app().join(CLI).to_string_lossy().into_owned()])
    }

    /// The login environment, pointed at this folder. Claude sign-in tokens are taken out: Muya does not use a Claude plan through Pi.
    pub fn env(&self, node: &str) -> Vec<(String, String)> {
        self.env_without(node, &[])
    }

    /// Without these names of the login shell. What Muya sets itself is added afterwards and so always stays.
    pub fn env_without(&self, node: &str, hidden: &[String]) -> Vec<(String, String)> {
        let login = login_env().iter().filter(|(k, _)| !hidden.contains(k));
        // Muya's own Node.js is for Pi alone: with it in the PATH, an agent's `npm install -g` would write into it.
        let node = if Path::new(node).starts_with(&self.0) { "/usr/bin/node" } else { node };
        env_from(login.map(|(k, v)| (k.clone(), v.clone())), node, &self.agent())
    }

    /// The gate and the settings are written before every start, so an older or edited copy is never used.
    pub fn write_config(&self) -> Result<(), String> {
        for d in [self.0.clone(), self.agent(), self.sessions(), self.tmp()] {
            private_dir(&d)?;
        }
        atomic_write(&self.gate(), GATE.as_bytes())?;
        // Under the names Pi starts; the gate puts this folder first for an agent in the sandbox.
        let search = self.0.join("search");
        private_dir(&search)?;
        for bin in ["rg", "fd"].map(|b| search.join(b)) {
            atomic_write_mode(&bin, SEARCH.as_bytes(), 0o700)?;
        }
        atomic_write(&self.agent().join("settings.json"), json!({"defaultProvider": PROVIDER}).to_string().as_bytes())
    }

    /// Writes the extension of a run with a grant and names it.
    pub fn write_model_fetch(&self) -> Result<PathBuf, String> {
        let at = self.model_fetch();
        atomic_write(&at, MODEL_FETCH.as_bytes())?;
        Ok(at)
    }

    pub fn model_fetch(&self) -> PathBuf {
        self.0.join("model_fetch.js")
    }

    /// Keeps the `muya-` entries of `models.json`, which are Muya's own, and leaves every other one as it is. Without any it
    /// neither creates the file nor writes when nothing changes. `entries` is asked under the lock, so no older list wins.
    pub fn write_models(&self, entries: impl FnOnce() -> Map<String, Value>) -> Result<(), String> {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let entries = entries();
        let at = self.agent().join("models.json");
        let old: Value = match std::fs::read(&at) {
            Ok(b) => serde_json::from_slice(&b).map_err(|_| "Pi's models.json could not be read.")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && entries.is_empty() => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(e.to_string()),
        };
        let mut next = old.clone();
        let providers = next.as_object_mut().ok_or("Pi's models.json could not be read.")?.entry("providers").or_insert_with(|| json!({}));
        let providers = providers.as_object_mut().ok_or("Pi's models.json could not be read.")?;
        providers.retain(|name, _| !name.starts_with("muya-"));
        providers.extend(entries);
        if next == old {
            return Ok(());
        }
        private_dir(&self.agent())?;
        atomic_write(&at, next.to_string().as_bytes())
    }

    /// Muya's own MCP server, the only one an agent can reach. One file serves all agents: each asks for its own tools.
    pub fn write_mcp(&self, server: &Value) -> Result<(), String> {
        let mut s = server.clone();
        // A command on a server or an approval can take long; "direct" shows the tools without a search first.
        s["exposure"] = json!("direct");
        // 50 minutes of waiting for the Password Store and the 60 that `run_with_secrets` may take.
        s["timeout"] = json!(7200);
        atomic_write(&self.agent().join("mcp.json"), json!({"mcpServers": {"muya": s}, "autoEnableCodemode": false}).to_string().as_bytes())
    }
}

pub(super) fn private_dir(d: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).map_err(|e| e.to_string())?;
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
}

pub fn env_from(login: impl Iterator<Item = (String, String)>, node: &str, agent_dir: &Path) -> Vec<(String, String)> {
    let gone = |k: &str| {
        k.starts_with("PI_") || k.starts_with("CLAUDE_CODE_") || ["CLAUDECODE", "ANTHROPIC_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN", "NODE_OPTIONS"].contains(&k)
    };
    let mut env: Vec<(String, String)> = login.filter(|(k, _)| !gone(k)).collect();
    let bin = Path::new(node).parent().unwrap_or(Path::new("/")).to_string_lossy().into_owned();
    match env.iter_mut().find(|(k, _)| k == "PATH") {
        Some((_, p)) if !p.split(':').any(|d| d == bin) => *p = format!("{p}:{bin}"),
        Some(_) => {}
        None => env.push(("PATH".into(), format!("/usr/bin:/bin:/usr/sbin:/sbin:{bin}"))),
    }
    env.push(("PI_CODING_AGENT_DIR".into(), agent_dir.to_string_lossy().into_owned()));
    env.push(("MUYA_BACKGROUND".into(), "1".into()));
    env
}

/// For a run with a grant: Node's own program rather than a wrapper, so that the started process is the one that
/// calls, and whether it can be told to open no debugger.
pub fn own_node(node: &str, env: &[(String, String)]) -> (String, bool) {
    let ask = |argv: &[String]| run(argv, "/", env, Duration::from_secs(5), |_| {}).ok().filter(|(ok, _)| *ok).map(|(_, out)| out);
    let said = ask(&[node.into(), "-p".into(), "process.execPath".into()]);
    let real = said.as_deref().and_then(|out| out.lines().map(str::trim).find(|l| l.starts_with('/') && Path::new(l).is_file()));
    let node = real.unwrap_or(node).to_string();
    let quiet = ask(&[node.clone(), "--disable-sigusr1".into(), "--version".into()]).is_some();
    (node, quiet)
}

/// The first `node` in these folders that runs and is new enough.
pub fn node_in(dirs: impl Iterator<Item = PathBuf>) -> Option<String> {
    pi_node::first(dirs, (Duration::from_secs(60), Duration::from_secs(5)), |_| true)
}

/// Runs to the end or to `limit`, whole group included. Gives success and the last 64 KB of stdout and stderr together.
pub(super) fn run(argv: &[String], cwd: &str, env: &[(String, String)], limit: Duration, started: impl FnOnce(i32)) -> Result<(bool, String), String> {
    let (r, w) = pipe_cloexec().map_err(|e| e.to_string())?;
    // SAFETY: both descriptors are fresh from pipe_cloexec and get exactly one owner.
    let (from, to) = unsafe { (File::from_raw_fd(r), File::from_raw_fd(w)) };
    let out = Stdio::Fd(to.as_raw_fd());
    let pid = spawn_cloexec(argv, Some(cwd), env, [Stdio::Null, out, out], true).map_err(|e| e.to_string())?;
    drop(to);
    started(pid);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let reader = std::thread::spawn(move || collect(from, &sink, |_| {}));
    let code = finish(pid, limit);
    let end = Instant::now() + Duration::from_secs(2);
    while !reader.is_finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = String::from_utf8_lossy(&seen.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
    Ok((code == Some(0), text))
}

/// The exit code; None = it was ended, by a signal or because it took too long.
pub(super) fn finish(pid: i32, limit: Duration) -> Option<i32> {
    let code = wait_timeout(pid, Some(limit));
    if code.is_none() {
        kill_group(pid, libc::SIGKILL);
        let _ = wait_timeout(pid, None);
    }
    code.flatten()
}

fn collect(mut from: File, sink: &Mutex<Vec<u8>>, mut on: impl FnMut(&str)) {
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = from.read(&mut buf) {
        let mut s = sink.lock().unwrap_or_else(|e| e.into_inner());
        s.extend_from_slice(&buf[..n]);
        let over = s.len().saturating_sub(64 * 1024);
        s.drain(..over);
        let text = String::from_utf8_lossy(&s).into_owned();
        drop(s);
        on(&text);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Job {
    Installing,
    SigningIn,
}

#[derive(Default)]
struct Doing {
    job: Option<Job>,
    pid: Option<i32>,
    cancelled: bool,
    error: Option<String>,
    /// The install is at Node.js.
    fetching_node: bool,
    /// The sign-in page, in case the browser did not open.
    link: Option<String>,
}

/// The slow steps, one at a time, each on its own thread. `changed` tells the app to ask for `status` again.
pub struct PiSetup {
    home: PiHome,
    changed: Box<dyn Fn() + Send + Sync>,
    doing: Mutex<Doing>,
    release: Release,
}

impl PiSetup {
    pub fn new(home: PiHome, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { home, changed: Box::new(changed), doing: Mutex::default(), release: Release::pinned() })
    }

    #[cfg(test)]
    pub(super) fn with_release(home: PiHome, release: Release) -> Arc<Self> {
        Arc::new(Self { home, changed: Box::new(|| {}), doing: Mutex::default(), release })
    }

    fn lock(&self) -> MutexGuard<'_, Doing> {
        self.doing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether Install would download Node.js: none is there, or Muya's own copy is older than the pinned one.
    fn wants_node(&self, found: Option<&Found>) -> bool {
        found.is_none_or(|f| f.older_than(&self.release))
    }

    pub fn status(&self) -> Value {
        let installed = self.home.installed();
        let found = self.home.node(!installed);
        let node = json!({"version": self.release.version, "mb": self.release.mb});
        let d = self.lock();
        json!({
            "version": VERSION, "installed": installed, "node": found.is_some(), "signedIn": self.home.signed_in(),
            "nodeDownload": self.wants_node(found.as_ref()).then_some(node), "fetchingNode": d.fetching_node,
            "busy": d.job.map(|j| if j == Job::Installing { "installing" } else { "signingIn" }),
            "error": d.error, "link": d.link,
        })
    }

    /// For the start of the service: what a crash or an update left of older downloads.
    pub fn tidy(&self) {
        let there = pi_node::find(Vec::new(), &self.home.0, |_| true).and_then(|f| f.own);
        pi_node::tidy(&self.home.0, there);
    }

    fn begin(self: &Arc<Self>, job: Job, work: impl FnOnce(&Self) -> Result<(), String> + Send + 'static) -> Result<(), String> {
        {
            let mut d = self.lock();
            if d.job.is_some() {
                return Err("Pi is still busy with the last step.".into());
            }
            *d = Doing { job: Some(job), ..Default::default() };
        }
        (self.changed)();
        let me = self.clone();
        std::thread::spawn(move || {
            // A panic must not leave the page busy for ever.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&me))).unwrap_or_else(|_| Err("Something went wrong inside Muya.".into()));
            let cancelled = me.lock().cancelled;
            *me.lock() = Doing { error: r.err().filter(|_| !cancelled), ..Default::default() };
            (me.changed)();
        });
        Ok(())
    }

    /// Remembers the process, or ends it at once if the operator has already cancelled.
    fn running(&self, pid: i32) {
        let mut d = self.lock();
        d.pid = Some(pid);
        if d.cancelled {
            kill_group(pid, libc::SIGTERM);
        }
    }

    fn gone(&self) {
        self.lock().pid = None;
    }

    pub fn cancel(&self) {
        let mut d = self.lock();
        d.cancelled = d.job.is_some();
        if let Some(pid) = d.pid {
            kill_group(pid, libc::SIGTERM);
        }
    }

    /// Does what is missing: Node.js, then Pi.
    pub fn install(self: &Arc<Self>) -> Result<(), String> {
        self.begin(Job::Installing, |me| {
            private_dir(&me.home.0)?;
            let there = me.home.installed();
            let mut found = me.home.node(!there);
            if me.wants_node(found.as_ref()) {
                found = Some(me.fetch_node()?);
                if there {
                    return Ok(());
                }
            }
            let found = found.ok_or(NO_NODE)?;
            let npm = pi_node::npm_for(&found.node, login_env().get("PATH").map_or("", String::as_str)).ok_or("npm was not found next to Node.js.")?;
            let part = me.home.0.join("app.partial");
            let _ = std::fs::remove_dir_all(&part);
            private_dir(&part)?;
            let r = me.install_into(&part, &found, &npm);
            if r.is_err() {
                let _ = std::fs::remove_dir_all(&part);
            }
            r
        })
    }

    fn fetch_node(&self) -> Result<Found, String> {
        let show = |on: bool| {
            self.lock().fetching_node = on;
            (self.changed)();
        };
        show(true);
        let running = |pid: Option<i32>| match pid {
            Some(pid) => self.running(pid),
            None => self.gone(),
        };
        let r = pi_node::install(&self.release, &self.home.0, login_env(), &pi_node::Job { stop: &|| self.lock().cancelled, running: &running });
        show(false);
        let found = r.map_err(|f: Fail| f.say())?;
        pi_node::tidy(&self.home.0, found.own);
        Ok(found)
    }

    fn install_into(&self, part: &Path, found: &Found, npm: &Path) -> Result<(), String> {
        let node = &found.node;
        std::fs::write(part.join("package.json"), PACKAGE).and_then(|()| std::fs::write(part.join("package-lock.json"), LOCK)).map_err(|e| e.to_string())?;
        let (cwd, mut env) = (part.to_string_lossy().into_owned(), self.home.env(node));
        // Who has no Node.js gets no `~/.npm` either. In `part`, so it goes with it.
        let cache = part.join("npm-cache");
        if found.own.is_some() {
            env.retain(|(k, _)| !k.eq_ignore_ascii_case("npm_config_cache"));
            env.push(("npm_config_cache".into(), cache.to_string_lossy().into_owned()));
        }
        let mut argv = pi_node::npm_command(node, npm);
        argv.extend(["ci", "--ignore-scripts", "--no-audit", "--no-fund", "--omit=dev"].map(String::from));
        let r = run(&argv, &cwd, &env, Duration::from_secs(15 * 60), |p| self.running(p));
        self.gone();
        let (ok, out) = r?;
        if !ok {
            return Err(format!("Pi could not be downloaded: {}", reason(&out)));
        }
        let argv = [node.to_string(), part.join(CLI).to_string_lossy().into_owned(), "--version".into()];
        let r = run(&argv, &cwd, &env, Duration::from_secs(30), |p| self.running(p));
        self.gone();
        let (ok, out) = r?;
        if !ok || !out.split_whitespace().any(|w| w == VERSION) {
            return Err(format!("Pi was downloaded but does not start: {}", reason(&out)));
        }
        if self.lock().cancelled {
            return Err("Cancelled.".into());
        }
        let _ = std::fs::remove_dir_all(&cache);
        let app = self.home.app();
        let _ = std::fs::remove_dir_all(&app);
        std::fs::rename(part, &app).map_err(|e| e.to_string())?;
        self.home.write_config()
    }

    /// Pi opens the browser itself and waits for the answer. It insists on a terminal, so it gets one.
    pub fn sign_in(self: &Arc<Self>) -> Result<(), String> {
        self.begin(Job::SigningIn, |me| {
            let mut argv = me.home.command()?;
            me.home.write_config()?;
            let env = me.home.env(&argv[0]);
            argv.extend(["auth", "login", PROVIDER].map(String::from));
            let (mut master, mut slave) = (0, 0);
            // Wide, so that a long link stays on one line.
            let mut size = libc::winsize { ws_row: 50, ws_col: 4096, ws_xpixel: 0, ws_ypixel: 0 };
            // SAFETY: openpty fills both descriptors or fails; each then gets exactly one owner.
            let (ours, theirs) = unsafe {
                if libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) != 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
                (File::from_raw_fd(master), File::from_raw_fd(slave))
            };
            let tty = Stdio::Fd(theirs.as_raw_fd());
            let pid = spawn_cloexec(&argv, Some(&me.home.agent().to_string_lossy()), &env, [tty, tty, tty], true).map_err(|e| e.to_string())?;
            drop(theirs);
            me.running(pid);
            let seen = Arc::new(Mutex::new(Vec::new()));
            let code = std::thread::scope(|s| {
                let ours = &ours;
                let sink = &seen;
                s.spawn(move || {
                    let Ok(from) = ours.try_clone() else { return };
                    collect(from, sink, |text| {
                        if me.lock().link.is_none() {
                            if let Some(l) = link(text) {
                                me.lock().link = Some(l);
                                (me.changed)();
                            }
                        }
                    });
                });
                finish(pid, Duration::from_secs(10 * 60))
            });
            me.gone();
            let out = String::from_utf8_lossy(&seen.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
            match code {
                Some(0) if me.home.signed_in() => Ok(()),
                None => Err("The sign-in was not finished in time. Try again.".into()),
                _ => Err(format!("The sign-in did not work: {}", reason(&out))),
            }
        })
    }

    pub fn sign_out(&self) -> Result<(), String> {
        if self.lock().job.is_some() {
            return Err("Pi is still busy with the last step.".into());
        }
        let mut argv = self.home.command()?;
        let env = self.home.env(&argv[0]);
        argv.extend(["auth", "logout", PROVIDER].map(String::from));
        let (_, out) = run(&argv, &self.home.agent().to_string_lossy(), &env, Duration::from_secs(30), |_| {})?;
        (self.changed)();
        if self.home.signed_in() { Err(format!("Pi could not sign out: {}", reason(&out))) } else { Ok(()) }
    }

    /// The models Pi can use right now, as `{id: "provider/model", name}`.
    pub fn models(&self) -> Result<Vec<Value>, String> {
        self.models_without(&[])
    }

    /// As a run sees them, which does not get these names of the login shell.
    pub fn models_without(&self, hidden: &[String]) -> Result<Vec<Value>, String> {
        let mut argv = self.home.command()?;
        self.home.write_config()?;
        let env = self.home.env_without(&argv[0], hidden);
        argv.extend(["--mode", "rpc", "--no-session", "--no-extensions", "--no-mcp", "--no-skills", "--no-context-files", "--no-approve", "--offline"].map(String::from));
        let pipe = || pipe_cloexec().map_err(|e| e.to_string());
        let ((in_r, in_w), (out_r, out_w)) = (pipe()?, pipe()?);
        // SAFETY: all four descriptors are fresh from pipe_cloexec and get exactly one owner.
        let (in_r, mut in_w, out_r, out_w) = unsafe { (File::from_raw_fd(in_r), File::from_raw_fd(in_w), File::from_raw_fd(out_r), File::from_raw_fd(out_w)) };
        let pid = spawn_cloexec(&argv, Some(&self.home.agent().to_string_lossy()), &env, [Stdio::Fd(in_r.as_raw_fd()), Stdio::Fd(out_w.as_raw_fd()), Stdio::Null], true)
            .map_err(|e| e.to_string())?;
        drop((in_r, out_w));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out_r.take(32 * 1024 * 1024)).split(b'\n').map_while(Result::ok) {
                match serde_json::from_slice::<Value>(&l) {
                    Ok(v) if v["command"] == "get_available_models" => {
                        let _ = tx.send(v);
                        return;
                    }
                    _ => {}
                }
            }
        });
        let _ = in_w.write_all(b"{\"type\":\"get_available_models\"}\n");
        let v = rx.recv_timeout(Duration::from_secs(20));
        drop(in_w);
        finish(pid, Duration::from_secs(3));
        let v = v.map_err(|_| "Pi did not list its models.")?;
        let text = |m: &Value, k: &str| m[k].as_str().unwrap_or_default().to_string();
        // Muya adds its own entries to the list itself.
        Ok(v["data"]["models"].as_array().into_iter().flatten().filter(|m| !text(m, "provider").starts_with("muya-")).map(|m| json!({"id": format!("{}/{}", text(m, "provider"), text(m, "id")), "name": text(m, "name")})).collect())
    }
}

/// The sign-in page in Pi's output, once its line is complete.
pub fn link(text: &str) -> Option<String> {
    let at = text.find("https://")?;
    let end = text[at..].find(char::is_whitespace)?;
    Some(text[at..at + end].to_string())
}

/// The last line that says something, without control characters or links.
pub fn reason(out: &str) -> String {
    let clean = |l: &str| l.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string();
    let lines: Vec<String> = out.lines().map(clean).filter(|l| !l.is_empty() && !l.contains("https://") && !l.contains("A complete log")).collect();
    let line = lines.iter().rev().find(|l| l.to_lowercase().contains("error") || l.to_lowercase().contains("fail")).or(lines.last());
    line.map_or_else(|| "no reason was given.".into(), |l| super::worker::cut(l, 300))
}
