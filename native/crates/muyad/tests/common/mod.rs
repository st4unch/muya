//! Shared harness for the P1.5 / P1.7 daemon tests: a ptyd built with its test hooks, an "old" and a "new" bundle
//! directory holding copies of it, an in-process `Muyad` whose sibling is the new copy, and an app client.
#![allow(dead_code)]

use muya_proto::{Control, Decoder, Frame, Role};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub fn wait_until(what: &str, within: Duration, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + within;
    while !ok() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// `target/debug/muya-ptyd` has the hooks only when the last build was a ptyd test build, so build one of our own.
pub fn hooked_ptyd() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let target = Path::new(env!("CARGO_BIN_EXE_muyad")).parent().unwrap().parent().unwrap().join("hooked-ptyd");
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let bin = target.join("debug/muya-ptyd");
        // Outside `cargo test` (a test binary run by hand) the copy an earlier `cargo test` built is used.
        let Ok(cargo) = std::env::var("CARGO") else {
            assert!(bin.exists(), "run through cargo test once to build the hooked ptyd");
            return bin;
        };
        let st = Command::new(cargo).current_dir(&workspace).args(["build", "--offline", "-p", "muya-ptyd", "--features", "test-hooks", "--target-dir"]).arg(&target).status();
        assert!(st.is_ok_and(|s| s.success()), "cargo build -p muya-ptyd --features test-hooks failed");
        bin
    })
    .clone()
}

/// In-process `spawn` writes the status line and history setup under `$HOME`; never the operator's (PRD §4).
pub fn fake_home() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // A test process cannot clean up after a panic or kill, so each run sweeps what dead runs left behind.
        for e in std::fs::read_dir("/tmp").into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let pid = name.strip_prefix("mhd-").and_then(|r| r.rsplit('-').next()).and_then(|p| p.parse::<i32>().ok());
            if pid.is_some_and(|p| p != std::process::id() as i32 && !alive(p)) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let home = PathBuf::from(format!("/tmp/mhd-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // SAFETY: first thing every test in this binary does, before any thread of ours reads the environment.
        unsafe { std::env::set_var("HOME", &home) };
    });
}

pub struct Ptyd {
    pub child: Child,
}

impl Ptyd {
    pub fn start(bin: &Path, sock: &Path, env: &[(&str, &str)]) -> Self {
        let _ = std::fs::remove_file(sock);
        let mut c = Command::new(bin);
        c.env("MUYA_PTYD_EXIT_WITH_PARENT", "1").arg("--socket").arg(sock);
        for (k, v) in env {
            c.env(k, v);
        }
        let child = c.spawn().unwrap();
        wait_until("ptyd socket", Duration::from_secs(10), || sock.exists());
        Self { child }
    }

    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }
}

impl Drop for Ptyd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `old/muya-ptyd` and `new/muya-ptyd` are separate files of one build: the trigger compares files, not versions (D15).
pub struct Bundle {
    pub dir: PathBuf,
    pub old: PathBuf,
    pub new: PathBuf,
    pub sock: PathBuf,
    pub state: PathBuf,
}

impl Bundle {
    pub fn new(tag: &str) -> Self {
        fake_home();
        let dir = PathBuf::from(format!("/tmp/mhd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["old", "new", "state", "work"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        // canonical: proc_pidpath reports /private/tmp, not /tmp.
        let dir = dir.canonicalize().unwrap();
        let bin = hooked_ptyd();
        let (old, new) = (dir.join("old/muya-ptyd"), dir.join("new/muya-ptyd"));
        std::fs::copy(&bin, &old).unwrap();
        std::fs::copy(&bin, &new).unwrap();
        // A fresh copy's first exec is slow under load (code-signing scan); warm it so the 2 s probe measures ptyd.
        for exe in [&old, &new] {
            let out = Command::new(exe).arg("--handoff-probe").output().unwrap();
            assert!(out.status.success(), "{} --handoff-probe failed", exe.display());
        }
        Self { sock: dir.join("p.sock"), state: dir.join("state"), old, new, dir }
    }

    pub fn work(&self) -> String {
        self.dir.join("work").to_string_lossy().into_owned()
    }

    /// A muyad that never exits the test process: link loss is recorded instead.
    pub fn muyad(&self, build: &str) -> (Arc<muyad::Muyad>, Arc<Mutex<Vec<i32>>>) {
        self.muyad_with(build, None)
    }

    pub fn muyad_with(&self, build: &str, verifier: Option<muyad::PtydVerifier>) -> (Arc<muyad::Muyad>, Arc<Mutex<Vec<i32>>>) {
        let m = muyad::Muyad::offline(&self.sock, build);
        if let Some(v) = verifier {
            m.set_ptyd_verifier(v);
        }
        m.set_state_dir(&self.state);
        m.set_sibling_ptyd(&self.new);
        m.set_claude_ids(|_| Default::default());
        let lost = Arc::new(Mutex::new(Vec::new()));
        let l = lost.clone();
        m.set_on_link_lost(move |code| l.lock().unwrap().push(code));
        m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Err(e) = m.ensure_link() {
            assert!(Instant::now() < deadline, "timed out: muyad links ({e:?})");
            std::thread::sleep(Duration::from_millis(20));
        }
        (m, lost)
    }
}

impl Bundle {
    /// A muyad on a `FakePtyd` (whose image is this test binary, never the sibling).
    pub fn muyad_on_fake(&self) -> (Arc<muyad::Muyad>, Arc<Mutex<Vec<i32>>>) {
        self.muyad("0.1.0+5.0.99")
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Moves every latch record back in time, as if [`muyad::handoff::TRANSIENT_RETRY_AFTER`] had passed.
pub fn age_latch(b: &Bundle) {
    let p = b.state.join(muyad::handoff::ATTEMPTS_FILE);
    let mut l: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    for r in l["attempts"].as_array_mut().unwrap() {
        r["at_ms"] = 0.into();
    }
    std::fs::write(&p, serde_json::to_vec(&l).unwrap()).unwrap();
}

pub fn pid_path(pid: i32) -> Option<PathBuf> {
    muyad::handoff::pid_path(pid)
}

/// An app on an in-process `serve` connection (no peer check: the harness is the app).
pub struct App {
    pub s: UnixStream,
    dec: Decoder,
    queue: VecDeque<Frame>,
    pub events: Vec<(String, String)>,
    next_req: u64,
}

impl App {
    pub fn connect(m: &Arc<muyad::Muyad>, minor: u16) -> Self {
        Self::connect_as(m, minor, muyad::rpc_bridge::Caller::Operator)
    }

    /// `caller` is what `main.rs` derives from the verified peer (`muyad::caller_for`); the `Hello` still says App.
    pub fn connect_as(m: &Arc<muyad::Muyad>, minor: u16, caller: muyad::rpc_bridge::Caller) -> Self {
        let (a, b) = UnixStream::pair().unwrap();
        let m = m.clone();
        std::thread::spawn(move || m.serve(b, caller));
        a.set_read_timeout(Some(Duration::from_millis(30))).unwrap();
        let mut app = Self { s: a, dec: Decoder::default(), queue: VecDeque::new(), events: Vec::new(), next_req: 1 };
        app.send(Control::Hello { major: muya_proto::PROTO_MAJOR, minor, role: Role::App, build: "test-app".into() });
        app.control(Duration::from_secs(5), |c| matches!(c, Control::Welcome { .. }).then_some(())).expect("welcome");
        app
    }

    pub fn send(&mut self, c: Control) {
        self.s.write_all(&Frame::Control(c).encode()).unwrap();
    }

    pub fn input(&mut self, session: u64, data: &[u8]) {
        self.s.write_all(&Frame::Input { session, data: data.to_vec() }.encode()).unwrap();
    }

    pub fn next(&mut self, within: Duration) -> Option<Frame> {
        let deadline = Instant::now() + within;
        let mut buf = [0u8; 65536];
        loop {
            while let Some(f) = self.queue.pop_front() {
                if let Frame::Control(Control::Event { name, payload }) = &f {
                    self.events.push((name.clone(), payload.clone()));
                    continue;
                }
                return Some(f);
            }
            if Instant::now() > deadline {
                return None;
            }
            match self.s.read(&mut buf) {
                Ok(0) => return None,
                Ok(n) => self.dec.push(&buf[..n]),
                Err(_) => {}
            }
            while let Ok(Some(f)) = self.dec.next_frame() {
                self.queue.push_back(f);
            }
        }
    }

    pub fn control<T>(&mut self, within: Duration, mut pick: impl FnMut(&Control) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            if let Some(Frame::Control(c)) = self.next(left)
                && let Some(v) = pick(&c)
            {
                return Some(v);
            }
        }
    }

    /// Drains frames for `d`, keeping events.
    pub fn pump(&mut self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            let _ = self.next(Duration::from_millis(20));
        }
    }

    pub fn rpc(&mut self, method: &str, params: &str) -> Result<serde_json::Value, String> {
        let req = self.next_req;
        self.next_req += 1;
        self.send(Control::Rpc { req, method: method.into(), params: params.into() });
        let (ok, result) = self
            .control(Duration::from_secs(20), |c| match c {
                Control::RpcReply { req: r, ok, result } if *r == req => Some((*ok, result.clone())),
                _ => None,
            })
            .expect("rpc reply");
        if ok { Ok(serde_json::from_str(&result).unwrap()) } else { Err(result) }
    }

    pub fn spawn(&mut self, argv: &[&str], cwd: &str) -> (u64, i32) {
        self.send(Control::Spawn { argv: argv.iter().map(|a| a.to_string()).collect(), cwd: cwd.into(), env: vec![], cols: 80, rows: 24, uuid: None });
        self.control(Duration::from_secs(15), |c| match c {
            Control::Spawned { id, pid } => Some((*id, *pid)),
            Control::Error { message, .. } => panic!("spawn: {message}"),
            _ => None,
        })
        .expect("spawned")
    }
}

pub fn text(m: &muyad::Muyad, id: u64) -> String {
    m.screen_text(id).unwrap_or_default()
}

/// The numbers of `c <n>` lines, in screen order.
pub fn counter_values(text: &str) -> Vec<u64> {
    text.lines().filter_map(|l| l.trim().strip_prefix("c ").and_then(|n| n.trim().parse().ok())).collect()
}

pub fn latch(b: &Bundle) -> serde_json::Value {
    std::fs::read_to_string(b.state.join(muyad::handoff::ATTEMPTS_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null)
}

#[derive(Clone, Copy)]
pub enum Script {
    /// Any `Handoff` is refused `Busy` (the test expects none).
    Never,
    Refuse { delay: Duration },
    RefuseAs(muya_proto::HandoffRefusal),
    ExecFails,
    StartThenVanish,
}

/// A stand-in ptyd in this process: enough protocol to be linked, a scripted answer to `Handoff`.
pub struct FakePtyd {
    stop: Arc<std::sync::atomic::AtomicBool>,
    conns: Arc<Mutex<Vec<UnixStream>>>,
    handoffs: Arc<std::sync::atomic::AtomicUsize>,
    input: Arc<Mutex<Vec<u8>>>,
    sock: PathBuf,
}

impl FakePtyd {
    pub fn start(sock: &Path, minor: u16, script: Script) -> Self {
        use std::sync::atomic::Ordering::SeqCst;
        let _ = std::fs::remove_file(sock);
        let listener = std::os::unix::net::UnixListener::bind(sock).unwrap();
        listener.set_nonblocking(true).unwrap();
        let me = Self { stop: Default::default(), conns: Default::default(), handoffs: Default::default(), input: Default::default(), sock: sock.to_owned() };
        let (stop, conns, handoffs, input, path) = (me.stop.clone(), me.conns.clone(), me.handoffs.clone(), me.input.clone(), sock.to_owned());
        std::thread::spawn(move || {
            while !stop.load(SeqCst) {
                let Ok((s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                s.set_nonblocking(false).unwrap();
                conns.lock().unwrap().push(s.try_clone().unwrap());
                let (stop, handoffs, input, conns, path) = (stop.clone(), handoffs.clone(), input.clone(), conns.clone(), path.clone());
                std::thread::spawn(move || {
                    let mut w = s.try_clone().unwrap();
                    let mut r = s;
                    let (mut dec, mut buf) = (Decoder::default(), [0u8; 65536]);
                    let say = |w: &mut UnixStream, c: Control| {
                        let _ = w.write_all(&Frame::Control(c).encode());
                    };
                    loop {
                        match r.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => dec.push(&buf[..n]),
                        }
                        while let Ok(Some(f)) = dec.next_frame() {
                            let c = match f {
                                Frame::Input { data, .. } => {
                                    input.lock().unwrap().extend(data);
                                    continue;
                                }
                                Frame::Control(c) => c,
                                Frame::Output { .. } => continue,
                            };
                            match c {
                                Control::Hello { .. } => say(&mut w, Control::Welcome { major: muya_proto::PROTO_MAJOR, minor, server_build: "0.1.0+5.0.12".into() }),
                                Control::List => say(&mut w, Control::Sessions { sessions: vec![] }),
                                Control::Handoff { .. } => {
                                    handoffs.fetch_add(1, SeqCst);
                                    use muya_proto::HandoffRefusal::*;
                                    match script {
                                        Script::Never => say(&mut w, Control::HandoffRefused { reason: Busy, detail: "not expected".into() }),
                                        Script::Refuse { delay } => {
                                            std::thread::sleep(delay);
                                            say(&mut w, Control::HandoffRefused { reason: VerifyFailed, detail: "scripted".into() });
                                        }
                                        Script::RefuseAs(reason) => say(&mut w, Control::HandoffRefused { reason, detail: "scripted".into() }),
                                        Script::ExecFails => {
                                            say(&mut w, Control::HandoffStarting { sessions: 0, schema: 1 });
                                            std::thread::sleep(Duration::from_millis(200));
                                            say(&mut w, Control::HandoffRefused { reason: ExecFailed, detail: "scripted".into() });
                                        }
                                        Script::StartThenVanish => {
                                            say(&mut w, Control::HandoffStarting { sessions: 0, schema: 1 });
                                            stop.store(true, SeqCst);
                                            let _ = std::fs::remove_file(&path);
                                            for c in conns.lock().unwrap().iter() {
                                                let _ = c.shutdown(std::net::Shutdown::Both);
                                            }
                                            return;
                                        }
                                    }
                                }
                                _ => say(&mut w, Control::Ok),
                            }
                        }
                    }
                });
            }
        });
        me
    }

    pub fn handoffs(&self) -> usize {
        self.handoffs.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn input(&self) -> Vec<u8> {
        self.input.lock().unwrap().clone()
    }

    pub fn close_all(&self) {
        for c in self.conns.lock().unwrap().iter() {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Drop for FakePtyd {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.close_all();
        let _ = std::fs::remove_file(&self.sock);
    }
}

/// The stand-in launchd: when `p` exits, start `bin` on the same socket (as launchd would from the registered plist).
pub fn relaunch_on_exit(mut p: Ptyd, bin: &Path, sock: &Path) -> std::thread::JoinHandle<Ptyd> {
    let (bin, sock) = (bin.to_owned(), sock.to_owned());
    std::thread::spawn(move || {
        let _ = p.child.wait();
        Ptyd::start(&bin, &sock, &[])
    })
}

pub fn events_named(app: &App, name: &str) -> Vec<serde_json::Value> {
    app.events.iter().filter(|(n, _)| n == name).map(|(_, p)| serde_json::from_str(p).unwrap()).collect()
}

/// On failure the reason ptyd or muyad gave is in the message (a refusal under load reads differently from a bug).
pub fn assert_handoff_ok(m: &Arc<muyad::Muyad>) {
    let got = m.evaluate();
    assert_eq!(got, Some("handoff_ok"), "status: {}", m.upgrade_status());
}
