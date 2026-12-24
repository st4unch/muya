//! One running agent process, whatever its engine: it writes JSON lines to stdin, reads them from stdout, and watches the exit.
//! What the lines mean is the engine's `Protocol`.

use super::{Notify, Snapshot, State};
use crate::schedules::kill_group;
use crate::spawn::{pipe_cloexec, spawn_cloexec, wait_timeout, Stdio};
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::FromRawFd;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(super) const SYSTEM_PROMPT: &str = "You are an agent working in the background for another agent or a person. \
Work only on the task you are given, in the current folder. Read before you change, keep changes small, and check your work. \
A permission may be refused: then say what you could not do instead of looking for a way around it. \
End with a short report: what you did, what you checked, what is left. \
If the task needs one of Muya's tools that you do not have (ssh, secrets, mcp, skills, sessions, operations, schedules), name it there: whoever started you can attach it.";

/// Muya's own MCP server, as an engine's configuration lists it. It asks the broker which tools this agent has.
pub(super) fn muya_server() -> Result<serde_json::Value, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = crate::app_location::stable_mcp_binary(&exe)?;
    Ok(serde_json::json!({"command": bin, "args": ["--agent"], "env": {"MUYA_SSH_BROKER_SOCK": crate::broker::socket_path()?}}))
}
/// The common instruction with the text of the agent's role.
pub(super) fn instructions(role: &str) -> String {
    if role.is_empty() { SYSTEM_PROMPT.into() } else { format!("{SYSTEM_PROMPT}\n\n{role}") }
}
pub(super) const MAX_REPLY: usize = 64 * 1024;
pub(super) const MAX_MESSAGE: usize = 256 * 1024;
/// One protocol line. A tool result can be large, but not endless.
const MAX_LINE: u64 = 32 * 1024 * 1024;
const TERM_GRACE: Duration = Duration::from_secs(3);

/// How to start an engine for one conversation.
pub struct Launch {
    /// For messages: "Claude Code", "Pi".
    pub label: &'static str,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub protocol: Box<dyn Protocol>,
    /// If set, the engine must call `Core::ready` within this time, or it is ended with this reason.
    pub must_be_ready: Option<(Duration, &'static str)>,
    /// Called with the process id after the spawn, before anything is read from it or sent to it.
    pub on_spawn: Option<OnSpawn>,
    /// Held until the process is gone, then dropped: what lasts exactly as long as the run.
    pub keep: Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// Why this must not be started at all.
    pub refused: Option<String>,
}

pub type OnSpawn = Box<dyn FnOnce(i32) + Send>;

pub trait Engine {
    fn launch(&self, session_id: &str, resume: bool) -> Launch;
}

/// Translates between an engine's lines and the snapshot. Called with the worker's lock held.
pub trait Protocol: Send {
    fn on_line(&mut self, core: &mut Core, line: &Value);
    /// Hands over a message; `core.snap.unread` counts it until the engine has read it.
    fn send(&mut self, core: &mut Core, text: &str) -> Result<(), String>;
    fn stop(&mut self, core: &mut Core) -> Result<(), String>;
    fn answer(&mut self, core: &mut Core, ask: &super::Ask, allow: bool) -> Result<(), String>;
}

/// The part of a worker every engine shares.
pub struct Core {
    pub snap: Snapshot,
    pub ready: bool,
    /// A second step before `ready` with its own limit and reason; the first limit then no longer counts.
    pub next_step: Option<(Duration, &'static str)>,
    in_next_step: bool,
    closing: bool,
    exited: bool,
    /// Why Muya ended the process itself.
    fatal: Option<String>,
    /// The writer thread ends, and with it the engine's stdin, when this goes away.
    tx: Option<Sender<String>>,
}

impl Core {
    pub fn write(&self, v: &Value) -> Result<(), String> {
        let gone = || "This agent is closed.".to_string();
        self.tx.as_ref().ok_or_else(gone)?.send(format!("{v}\n")).map_err(|_| gone())
    }

    pub fn is_open(&self) -> bool {
        self.tx.is_some()
    }

    /// Ends the process with `why` as the agent's error.
    pub fn fail(&mut self, why: &str) {
        self.fatal.get_or_insert_with(|| why.into());
        self.tx = None;
    }

    /// An open question always shows as waiting.
    fn settle(&mut self) {
        if !self.snap.asks.is_empty() {
            self.snap.state = State::Waiting;
        } else if self.snap.state == State::Waiting {
            self.snap.state = State::Working;
        }
    }
}

struct Inner {
    core: Core,
    protocol: Box<dyn Protocol>,
}

pub(super) fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.into();
    }
    let end = (0..=max).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
    format!("{}…", &s[..end])
}

/// Of a text that is too long the start and, above all, the end: that is where an answer says what came out.
pub(super) fn cut_middle(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.into();
    }
    let from = (s.len() - max / 8 * 7..).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
    format!("{}\n{}", cut(s, max / 8 - 8), &s[from..])
}

pub(super) fn uuid() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

type Shared = Arc<Mutex<Inner>>;

fn lock(s: &Shared) -> MutexGuard<'_, Inner> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// One running agent. Dropping it ends the process group.
pub struct Worker {
    pid: i32,
    inner: Shared,
}

impl Worker {
    /// Starts a new conversation, or reopens the one named by `resume`.
    pub fn start(spec: &dyn Engine, resume: Option<&str>) -> Result<Self, String> {
        Self::start_with(spec, resume, Arc::new(|| {}))
    }

    /// `notify` runs, without any lock held, whenever the snapshot may have changed by itself.
    pub fn start_with(spec: &dyn Engine, resume: Option<&str>, notify: Notify) -> Result<Self, String> {
        let session_id = resume.map(str::to_owned).unwrap_or_else(uuid);
        let Launch { label, argv, cwd, env, protocol, must_be_ready, on_spawn, keep, refused } = spec.launch(&session_id, resume.is_some());
        if let Some(why) = refused {
            return Err(why);
        }
        // SAFETY (all three): each descriptor comes fresh from pipe_cloexec and gets exactly one owner.
        let pipe = || pipe_cloexec().map(|(r, w)| unsafe { (File::from_raw_fd(r), File::from_raw_fd(w)) }).map_err(|e| e.to_string());
        let ((in_r, in_w), (out_r, out_w), (err_r, err_w)) = (pipe()?, pipe()?, pipe()?);
        use std::os::fd::AsRawFd;
        let pid = spawn_cloexec(
            &argv,
            Some(&cwd),
            &env,
            [Stdio::Fd(in_r.as_raw_fd()), Stdio::Fd(out_w.as_raw_fd()), Stdio::Fd(err_w.as_raw_fd())],
            true,
        )
        .map_err(|e| format!("Could not start {label}: {e}"))?;
        drop((in_r, out_w, err_w));
        if let Some(bind) = on_spawn {
            bind(pid);
        }

        let (tx, rx) = channel::<String>();
        let snap = Snapshot {
            session_id,
            state: State::Starting,
            asks: vec![],
            last_reply: String::new(),
            unread: 0,
            key_source: String::new(),
            has_history: resume.is_some(),
            error: None,
            refused_model: false,
            tokens: Default::default(),
        };
        let core = Core { snap, ready: must_be_ready.is_none(), next_step: None, in_next_step: false, closing: false, exited: false, fatal: None, tx: Some(tx) };
        let inner: Shared = Arc::new(Mutex::new(Inner { core, protocol }));
        // Writing has its own thread: a worker that stops reading must not block its caller.
        std::thread::spawn(move || {
            let mut to = in_w;
            while let Ok(line) = rx.recv() {
                if to.write_all(line.as_bytes()).is_err() {
                    break;
                }
            }
        });
        let last_err = Arc::new(Mutex::new(String::new()));
        let err_to = last_err.clone();
        let errors = std::thread::spawn(move || {
            for l in BufReader::new(err_r).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&l).trim().to_string();
                if !l.is_empty() {
                    *err_to.lock().unwrap_or_else(|e| e.into_inner()) = cut(&l, 500);
                }
            }
        });
        let (shared, told) = (inner.clone(), notify.clone());
        let reader = std::thread::spawn(move || {
            let mut from = BufReader::new(out_r);
            let mut line = Vec::new();
            loop {
                line.clear();
                match (&mut from).take(MAX_LINE).read_until(b'\n', &mut line) {
                    Ok(n) if n > 0 => {}
                    _ => break,
                }
                if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                    let changed = {
                        let mut g = lock(&shared);
                        let key = |i: &Inner| (i.core.snap.state, i.core.snap.asks.len(), i.core.snap.unread, i.core.snap.last_reply.len(), i.core.snap.error.is_some(), i.core.snap.tokens);
                        let before = key(&g);
                        let Inner { core, protocol } = &mut *g;
                        protocol.on_line(core, &v);
                        core.settle();
                        if let Some((limit, why)) = core.next_step.take() {
                            core.in_next_step = true;
                            end_unless_ready(pid, shared.clone(), limit, why);
                        }
                        if core.fatal.is_some() && !core.exited {
                            kill_group(pid, libc::SIGTERM);
                        }
                        before != key(&g) || v["type"] == "result"
                    };
                    if changed {
                        told();
                    }
                }
            }
            // No more output can come: closing stdin asks for a normal exit, the group signal follows.
            lock(&shared).core.tx = None;
            std::thread::sleep(Duration::from_millis(500));
            end_group(pid, &shared);
        });
        // The exit is watched on the process itself: a child it leaves behind can hold stdout open.
        let shared = inner.clone();
        std::thread::spawn(move || {
            let code = wait_timeout(pid, None).flatten();
            // Before anything says it is gone, so that the next run of this agent cannot lose its own.
            drop(keep);
            lock(&shared).core.exited = true;
            kill_group(pid, libc::SIGTERM);
            let end = Instant::now() + TERM_GRACE;
            while !(reader.is_finished() && errors.is_finished()) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            kill_group(pid, libc::SIGKILL);
            let mut guard = lock(&shared);
            let g = &mut guard.core;
            g.tx = None;
            g.snap.asks.clear();
            g.snap.unread = 0;
            if g.closing {
                g.snap.state = State::Closed;
            } else {
                g.snap.state = State::Failed;
                let e = last_err.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let seen = if e.is_empty() { format!("{label} ended unexpectedly (code {code:?}).") } else { e };
                g.snap.error = Some(g.fatal.take().unwrap_or(seen));
            }
            drop(guard);
            notify();
        });
        if let Some((limit, why)) = must_be_ready {
            let shared = inner.clone();
            std::thread::spawn(move || {
                std::thread::sleep(limit);
                if !lock(&shared).core.in_next_step {
                    fail_unless_ready(pid, &shared, why);
                }
            });
        }
        Ok(Self { pid, inner })
    }

    /// The process, which is also its group and its login session.
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Closing or gone: it takes no more messages.
    pub fn is_ending(&self) -> bool {
        lock(&self.inner).core.tx.is_none()
    }

    pub fn snapshot(&self) -> Snapshot {
        lock(&self.inner).core.snap.clone()
    }

    /// Read at the worker's next step while it works; starts a turn while it is idle.
    pub fn send(&self, text: &str) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err("The message is empty.".into());
        }
        if text.len() > MAX_MESSAGE {
            return Err("The message is too long (256 KB at most).".into());
        }
        self.with(|p, core| {
            p.send(core, text)?;
            core.snap.error = None;
            core.snap.state = State::Working;
            Ok(())
        })
    }

    /// Without its last answer, nothing old can pass for the answer to the next message.
    pub(super) fn forget_reply(&self) {
        let _ = self.with(|_, core| {
            core.snap.last_reply.clear();
            Ok(())
        });
    }

    /// Ends the current turn; the worker stays open.
    pub fn stop(&self) -> Result<(), String> {
        self.with(|p, core| p.stop(core))
    }

    pub fn answer(&self, ask_id: &str, allow: bool) -> Result<(), String> {
        self.with(|p, core| {
            let i = core.snap.asks.iter().position(|a| a.id == ask_id).ok_or("This question is no longer open.")?;
            let ask = core.snap.asks[i].clone();
            p.answer(core, &ask, allow)?;
            core.snap.asks.remove(i);
            Ok(())
        })
    }

    fn with<T>(&self, f: impl FnOnce(&mut dyn Protocol, &mut Core) -> Result<T, String>) -> Result<T, String> {
        let mut g = lock(&self.inner);
        let Inner { core, protocol } = &mut *g;
        let r = f(protocol.as_mut(), core);
        core.settle();
        r
    }

    /// Ends the process group. The conversation stays on disk and can be reopened.
    pub fn close(&self) {
        let mut g = lock(&self.inner);
        g.core.closing = true;
        g.core.tx = None;
        drop(g);
        end_group(self.pid, &self.inner);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.close();
    }
}

fn fail_unless_ready(pid: i32, shared: &Shared, why: &str) {
    let late = {
        let mut g = lock(shared);
        let late = !g.core.ready && !g.core.exited && !g.core.closing;
        if late {
            g.core.fail(why);
        }
        late
    };
    if late {
        end_group(pid, shared);
    }
}

fn end_unless_ready(pid: i32, shared: Shared, limit: Duration, why: &'static str) {
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        fail_unless_ready(pid, &shared, why);
    });
}

/// Asks the process group to end, and forces it after a grace period. Does nothing once the process is gone.
fn end_group(pid: i32, shared: &Shared) {
    if lock(shared).core.exited {
        return;
    }
    kill_group(pid, libc::SIGTERM);
    let shared = shared.clone();
    std::thread::spawn(move || {
        std::thread::sleep(TERM_GRACE);
        if !lock(&shared).core.exited {
            kill_group(pid, libc::SIGKILL);
        }
    });
}
