//! Shared harness for the handoff tests: a protocol client, a ptyd child process and an in-process daemon.
#![allow(dead_code)]

use muya_proto::{Control, Decoder, Frame, Role};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const BIN: &str = env!("CARGO_BIN_EXE_muya-ptyd");

/// A short private directory (sun_path is 103 bytes).
pub fn tmpdir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let d = PathBuf::from(format!("/tmp/mph-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // proc_pidpath reports the resolved path (/tmp is a link to /private/tmp).
    std::fs::canonicalize(&d).unwrap()
}

pub struct Conn {
    pub s: UnixStream,
    dec: Decoder,
    pending: Vec<Frame>,
    pub output: std::collections::HashMap<u64, Vec<u8>>,
    pub closed: bool,
}

impl Conn {
    pub fn over(s: UnixStream) -> Self {
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        Self { s, dec: Decoder::default(), pending: Vec::new(), output: Default::default(), closed: false }
    }
    pub fn connect(path: &Path) -> Self {
        Self::over(UnixStream::connect(path).unwrap())
    }
    pub fn hello(mut self, role: Role) -> Self {
        self.send(Frame::Control(muya_proto::hello(role, "test")));
        let w = self.control();
        assert!(matches!(w, Control::Welcome { .. }), "{w:?}");
        self
    }
    pub fn send(&mut self, f: Frame) {
        let _ = self.s.write_all(&f.encode());
    }
    pub fn pump(&mut self) {
        let mut buf = [0u8; 65536];
        match self.s.read(&mut buf) {
            Ok(0) => self.closed = true,
            Ok(n) => self.dec.push(&buf[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => self.closed = true,
        }
        while let Ok(Some(f)) = self.dec.next_frame() {
            if let Frame::Output { session, data, .. } = &f {
                self.output.entry(*session).or_default().extend_from_slice(data);
            }
            self.pending.push(f);
        }
    }
    /// The next control frame that is not an Exited event; `None` when the connection closed first.
    pub fn try_control(&mut self, within: Duration) -> Option<Control> {
        let deadline = Instant::now() + within;
        loop {
            if let Some(i) = self.pending.iter().position(|f| matches!(f, Frame::Control(c) if !matches!(c, Control::Exited { .. }))) {
                let Frame::Control(c) = self.pending.remove(i) else { unreachable!() };
                return Some(c);
            }
            if self.closed || Instant::now() >= deadline {
                return None;
            }
            self.pump();
        }
    }
    pub fn control(&mut self) -> Control {
        self.try_control(Duration::from_secs(20)).expect("no reply")
    }
    pub fn request(&mut self, c: Control) -> Control {
        self.send(Frame::Control(c));
        self.control()
    }
    pub fn spawn(&mut self, script: &str, uuid: Option<String>) -> (u64, i32) {
        match self.request(Control::Spawn { argv: vec!["/bin/sh".into(), "-c".into(), script.into()], cwd: "/tmp".into(), env: vec![], cols: 80, rows: 24, uuid }) {
            Control::Spawned { id, pid } => (id, pid),
            other => panic!("{other:?}"),
        }
    }
    pub fn list(&mut self) -> Vec<muya_proto::SessionInfo> {
        match self.request(Control::List) {
            Control::Sessions { sessions } => sessions,
            other => panic!("{other:?}"),
        }
    }
    /// Attaches and waits until the output of `id` contains `needle`.
    pub fn wait_output(&mut self, id: u64, needle: &str, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if String::from_utf8_lossy(self.output.get(&id).map_or(&[][..], |v| v)).contains(needle) {
                return true;
            }
            self.pump();
        }
        false
    }
    pub fn attach(&mut self, id: u64) {
        match self.request(Control::Attach { id }) {
            Control::Attached { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    pub fn type_in(&mut self, id: u64, text: &str) {
        self.send(Frame::Input { session: id, data: text.as_bytes().to_vec() });
    }
}

/// A `muya-ptyd` child process started from `exe` (a copy of the test binary, so a handoff can name another file).
pub struct PtydProc {
    pub child: Child,
    pub sock: PathBuf,
    pub dir: PathBuf,
    pub log: PathBuf,
}

impl PtydProc {
    pub fn start(dir: &Path, exe: &Path, env: &[(&str, &str)]) -> Self {
        let sock = dir.join("p.sock");
        let log = dir.join("ptyd.log");
        let mut cmd = Command::new(exe);
        cmd.env("MUYA_PTYD_EXIT_WITH_PARENT", "1").arg("--socket").arg(&sock).stderr(std::fs::File::create(&log).unwrap());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !sock.exists() {
            assert!(Instant::now() < deadline, "ptyd did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        Self { child, sock, dir: dir.to_owned(), log }
    }
    pub fn client(&self) -> Conn {
        Conn::connect(&self.sock).hello(Role::Muyad)
    }
    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }
    pub fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

/// Closes every session and waits for its process to be gone, so PTYs do not pile up across tests (openpty fails
/// under that churn). Skipped while unwinding: a second panic there would abort the test binary.
fn close_and_wait(list_and_close: impl FnOnce() -> Vec<i32>) {
    if std::thread::panicking() {
        return;
    }
    let pids = std::panic::catch_unwind(std::panic::AssertUnwindSafe(list_and_close)).unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(3);
    while pids.iter().any(|&p| p > 0 && unsafe { libc::kill(p, 0) } == 0) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn close_all(c: &mut Conn) -> Vec<i32> {
    let sessions = c.list();
    for s in &sessions {
        let _ = c.request(Control::Close { id: s.id });
    }
    sessions.iter().filter(|s| s.exited.is_none()).map(|s| s.pid).collect()
}

impl Drop for PtydProc {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            close_and_wait(|| close_all(&mut self.client()));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Copies the test binary to `dir/name` (same content, same cdhash: the "reinstall" shape of D15).
pub fn copy_bin(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::copy(BIN, &p).unwrap();
    p
}

pub fn exe_path_of(pid: i32) -> Option<PathBuf> {
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| PathBuf::from(String::from_utf8_lossy(&buf[..n as usize]).into_owned()))
}

/// A daemon in this test process, served over a socket pair, with a real listener to hand over. Sessions it starts
/// are children of the test process; dropping it closes them.
pub struct InProc {
    pub d: Arc<muya_ptyd::Daemon>,
    pub dir: PathBuf,
    _listener: UnixListener,
}

impl InProc {
    pub fn new(tag: &str) -> Self {
        let dir = tmpdir(tag);
        let listener = UnixListener::bind(dir.join("l.sock")).unwrap();
        let d = muya_ptyd::Daemon::new("test");
        d.set_helper(Path::new(BIN));
        use std::os::fd::AsRawFd;
        d.set_listener(listener.as_raw_fd(), &dir.join("l.sock").to_string_lossy());
        Self { d, dir, _listener: listener }
    }
    pub fn client(&self) -> Conn {
        let (a, b) = UnixStream::pair().unwrap();
        let d = self.d.clone();
        std::thread::spawn(move || d.serve(b));
        Conn::over(a).hello(Role::Muyad)
    }
}

impl Drop for InProc {
    fn drop(&mut self) {
        close_and_wait(|| close_all(&mut self.client()));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Writes an executable shell script (a stand-in "new binary" for fault injection).
pub fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// Every session listed and typeable: a `cat` session echoes what is typed.
pub fn assert_typeable(c: &mut Conn, id: u64, token: &str) {
    c.attach(id);
    c.type_in(id, &format!("{token}\n"));
    assert!(c.wait_output(id, &format!("{token}\r\n{token}"), Duration::from_secs(5)), "session {id} did not echo {token}");
}
