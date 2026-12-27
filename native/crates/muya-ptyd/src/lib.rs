//! `muya-ptyd` (PRD §5): owns PTY masters and their children, a bounded memory-only output ring
//! and a mode tracker per session, and fans output out to attached clients (muyad). It does no
//! VT parsing beyond the tracker, has no network, holds no secrets, writes no terminal content
//! to disk. muyad can crash and re-adopt every session (Faz 0 S4).
//!
//! Faz 0 rules applied here: IUTF8 on the slave after it is opened; no CLAUDE* variable reaches a
//! session; fixed-capacity ring; a slow or dead client is dropped, never waited for; peers are
//! checked once per connection and refused when they run inside one of our sessions.

pub mod handoff;
pub mod ring;
pub mod tracker;

use muya_proto::{Control, Decoder, ErrorCode, Frame, HandoffRefusal, Role, SessionInfo};
use ring::Ring;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;
use tracker::ModeTracker;

/// A client that writes slower than this is dropped; it re-attaches and resyncs (PRD §5).
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_millis(500);

pub use muya_proto::PARK_MAX_BYTES;

/// This daemon's own identity, taken by build.rs from the plist it embeds (an e2e build reports its renamed id).
const BUNDLE_ID: &str = env!("MUYA_DAEMON_BUNDLE_ID");

/// What a daemon probes with unless a test injects another (D10): a test or e2e build never touches the real
/// folders, whatever `HOME` it inherits; a release build uses the passwd-home gate.
pub fn default_prober() -> FolderProbeFn {
    default_prober_with(Arc::new(muya_peer::folder_probe::list_dir))
}

#[doc(hidden)]
#[cfg(any(test, feature = "test-hooks", feature = "e2e"))]
pub fn default_prober_with(_list: muya_peer::folder_probe::Lister) -> FolderProbeFn {
    muya_peer::folder_probe::inert_prober()
}

#[doc(hidden)]
#[cfg(not(any(test, feature = "test-hooks", feature = "e2e")))]
pub fn default_prober_with(list: muya_peer::folder_probe::Lister) -> FolderProbeFn {
    muya_peer::folder_probe::make_prober(muya_peer::folder_probe::real_install, muya_peer::passwd_home, list)
}

pub use muya_peer::folder_probe::ProbeFn as FolderProbeFn;

/// A probe whose result frame has not been sent yet. Whoever removes the entry (the probe thread when the listing
/// ends, or `interrupt_probes`) sends the one result frame, so a connection never gets two for one request.
struct PendingProbe {
    conn: u64,
    folder: String,
    client: Arc<Client>,
}

struct ProbeState(Mutex<Arc<muya_peer::folder_probe::FolderProbes>>);

impl Default for ProbeState {
    fn default() -> Self {
        Self(Mutex::new(Arc::new(muya_peer::folder_probe::FolderProbes::new(default_prober(), muya_peer::folder_probe::PROBE_DEADLINE))))
    }
}

/// A session's VT snapshot that a planned `muyad` exit left here (P1.7). Memory only, wiped when dropped.
struct ParkSlot {
    seq: u64,
    data: Vec<u8>,
    conn: u64,
}

impl Drop for ParkSlot {
    fn drop(&mut self) {
        self.data.iter_mut().for_each(|b| unsafe { std::ptr::write_volatile(b, 0) });
    }
}

pub struct Client {
    out: Mutex<UnixStream>,
}

impl Client {
    pub fn send(&self, frame: &Frame) -> io::Result<()> {
        self.send_raw(&frame.encode())
    }
    fn send_raw(&self, bytes: &[u8]) -> io::Result<()> {
        self.out.lock().unwrap().write_all(bytes)
    }
}

struct SessionState {
    ring: Ring,
    tracker: ModeTracker,
    subs: Vec<Arc<Client>>,
    exited: Option<i32>,
    cols: u16,
    rows: u16,
}

pub struct Session {
    pub id: u64,
    pub pid: i32,
    /// The folder the session was started in.
    pub cwd: String,
    pub uuid: Option<String>,
    master: OwnedFd,
    state: Mutex<SessionState>,
}

impl Session {
    fn info(&self) -> SessionInfo {
        let st = self.state.lock().unwrap();
        SessionInfo {
            id: self.id,
            pid: self.pid,
            cols: st.cols,
            rows: st.rows,
            end_seq: st.ring.end(),
            exited: st.exited,
            cwd: self.cwd.clone(),
            uuid: self.uuid.clone(),
        }
    }

    fn write_input(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let n =
                unsafe { libc::write(self.master.as_raw_fd(), data.as_ptr().cast(), data.len()) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            data = &data[n as usize..];
        }
        Ok(())
    }

    fn set_size(&self, cols: u16, rows: u16) {
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
        let mut st = self.state.lock().unwrap();
        (st.cols, st.rows) = (cols, rows);
    }
}

/// Bytes a pump has read but not pushed into the ring would die with its thread at the exec, so a handoff parks every
/// pump at the top of its loop (pumps poll their master and the `wake` pipe; P1.2).
struct Quiesce {
    state: Mutex<QuiesceState>,
    cv: Condvar,
    wake_r: OwnedFd,
    wake_w: OwnedFd,
}

#[derive(Default)]
struct QuiesceState {
    requested: bool,
    parked: usize,
    active: usize,
}

impl Default for Quiesce {
    fn default() -> Self {
        let mut p = [0; 2];
        assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0, "pipe: {}", io::Error::last_os_error());
        for fd in p {
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            }
        }
        let (wake_r, wake_w) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
        Self { state: Mutex::default(), cv: Condvar::new(), wake_r, wake_w }
    }
}

impl Quiesce {
    fn checkpoint(&self) {
        let mut st = self.state.lock().unwrap();
        while st.requested {
            st.parked += 1;
            self.cv.notify_all();
            st = self.cv.wait(st).unwrap();
            st.parked -= 1;
        }
    }

    /// A timeout withdraws the request: a pump stuck elsewhere must not freeze every session's output.
    fn park_all(&self, timeout: Duration) -> bool {
        let mut st = self.state.lock().unwrap();
        st.requested = true;
        unsafe { libc::write(self.wake_w.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
        let deadline = std::time::Instant::now() + timeout;
        while st.parked < st.active {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                drop(st);
                self.release();
                return false;
            }
            st = self.cv.wait_timeout(st, left).unwrap().0;
        }
        true
    }

    fn release(&self) {
        let mut buf = [0u8; 64];
        while unsafe { libc::read(self.wake_r.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
        self.state.lock().unwrap().requested = false;
        self.cv.notify_all();
    }

    fn pump_started(&self) {
        self.state.lock().unwrap().active += 1;
    }

    fn pump_ended(&self) {
        self.state.lock().unwrap().active -= 1;
        self.cv.notify_all();
    }
}

/// Compile-time only (D11): a run-time switch in a shipped daemon could make an update end sessions again.
#[cfg(feature = "test-hooks")]
#[derive(Default, Clone)]
pub struct HandoffHooks {
    pub exec_path: Option<String>,
    pub force_schema: Option<u16>,
    pub pause: Duration,
}

#[derive(Default)]
pub struct Daemon {
    sessions: Mutex<BTreeMap<u64, Arc<Session>>>,
    next_id: AtomicU64,
    pub build: String,
    /// Runs after an accepted `Upgrade` once its reply is written: the binary exits so launchd starts
    /// the new build. Unset (tests driving the library) = the daemon only ends its sessions.
    on_upgrade: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Shared by every table change and the reaping waitpid, exclusive from serialization to exec: the blob must
    /// describe exactly what the new image inherits (D21).
    gate: RwLock<()>,
    quiesce: Quiesce,
    handing_off: AtomicBool,
    listener: Mutex<Option<(RawFd, String)>>,
    helper: Mutex<Option<std::path::PathBuf>>,
    #[cfg(feature = "test-hooks")]
    hooks: Mutex<HandoffHooks>,
    /// Parked snapshots by session uuid; held only until the next muyad link has had its chance to take them.
    parks: Mutex<std::collections::HashMap<String, ParkSlot>>,
    next_conn: AtomicU64,
    probes: ProbeState,
    pending_probes: Mutex<Vec<PendingProbe>>,
}

impl Daemon {
    pub fn new(build: &str) -> Arc<Self> {
        Arc::new(Self {
            build: build.to_owned(),
            next_id: AtomicU64::new(1),
            ..Default::default()
        })
    }

    pub fn set_listener(&self, fd: RawFd, path: &str) {
        *self.listener.lock().unwrap() = Some((fd, path.to_owned()));
    }

    /// For library users (tests) whose own executable is not muya-ptyd and cannot serve `--exec-with-ctty`.
    pub fn set_helper(&self, path: &std::path::Path) {
        *self.helper.lock().unwrap() = Some(path.to_owned());
    }

    /// Replaces the folder prober and its deadline (tests; the default is [`default_prober`]).
    pub fn set_folder_prober(&self, prober: FolderProbeFn, deadline: Duration) {
        *self.probes.0.lock().unwrap() = Arc::new(muya_peer::folder_probe::FolderProbes::new(prober, deadline));
    }

    #[cfg(feature = "test-hooks")]
    pub fn set_handoff_hooks(&self, h: HandoffHooks) {
        *self.hooks.lock().unwrap() = h;
    }

    #[doc(hidden)]
    pub fn master_fds(&self) -> Vec<(u64, RawFd)> {
        self.sessions.lock().unwrap().values().map(|s| (s.id, s.master.as_raw_fd())).collect()
    }

    /// Installs what happens after an `Upgrade` (once).
    pub fn set_on_upgrade(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.on_upgrade.set(Box::new(f));
    }

    /// The sessions as the version-skew error and the upgrade plan list them (no Claude ids: ptyd
    /// does not know them; muyad adds them).
    fn live_sessions(&self) -> Vec<muya_proto::LiveSession> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .map(|s| {
                let i = s.info();
                muya_proto::LiveSession { id: i.id, pid: i.pid, cwd: i.cwd, claude_session_id: None, exited: i.exited }
            })
            .collect()
    }

    /// Session ids of every live child: peers inside these sessions are refused.
    pub fn session_sids(&self) -> Vec<i32> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .map(|s| s.pid)
            .collect()
    }

    pub fn spawn(
        self: &Arc<Self>,
        argv: &[String],
        cwd: &str,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> io::Result<(u64, i32)> {
        self.spawn_with_uuid(argv, cwd, env, cols, rows, None)
    }

    /// A uuid ptyd already holds is refused, so a retried spawn never duplicates a session.
    pub fn spawn_with_uuid(
        self: &Arc<Self>,
        argv: &[String],
        cwd: &str,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
        uuid: Option<&str>,
    ) -> io::Result<(u64, i32)> {
        if argv.is_empty() {
            return Err(io::Error::other("empty argv"));
        }
        if let Some(u) = uuid
            && !muya_proto::is_uuid(u)
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "uuid is not a lowercase version-4 UUID"));
        }
        let _gate = self.gate.read().unwrap();
        if let Some(u) = uuid
            && self.sessions.lock().unwrap().values().any(|s| s.uuid.as_deref() == Some(u))
        {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "a session with this uuid exists"));
        }
        let (mut m, mut s) = (0, 0);
        let mut ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // The name comes from openpty itself: asking for it later (ttyname_r) fails with ERANGE while other
        // programs open and close terminals.
        let mut tty_buf = [0 as libc::c_char; 128];
        retry_open(|| {
            let r = unsafe { libc::openpty(&mut m, &mut s, tty_buf.as_mut_ptr(), std::ptr::null_mut(), &mut ws) };
            if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        })
        .map_err(|e| step("open a terminal", e))?;
        let tty = unsafe { std::ffi::CStr::from_ptr(tty_buf.as_ptr()) }.to_owned();
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
        unsafe {
            libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            // openpty already opened the slave (macOS resets tty settings on that first open),
            // so settings made now stick. IUTF8: Backspace erases a whole UTF-8 character (S3).
            let mut t: libc::termios = std::mem::zeroed();
            libc::tcgetattr(slave.as_raw_fd(), &mut t);
            t.c_iflag |= libc::IUTF8;
            libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &t);
        }
        // The app's own Claude markers must never reach a session (Faz 0 corpus finding).
        let env: Vec<(String, String)> = env
            .iter()
            .filter(|(k, _)| !k.starts_with("CLAUDE"))
            .cloned()
            .collect();
        let helper = match self.helper.lock().unwrap().clone() {
            Some(p) => p,
            None => std::env::current_exe()?,
        };
        let pid = spawn_session(&helper, argv, cwd, &env, &tty)?;
        drop(slave);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let session = Arc::new(Session {
            id,
            pid,
            cwd: cwd.to_owned(),
            uuid: uuid.map(str::to_owned),
            master,
            state: Mutex::new(SessionState {
                ring: Ring::default(),
                tracker: ModeTracker::default(),
                subs: Vec::new(),
                exited: None,
                cols,
                rows,
            }),
        });
        self.sessions.lock().unwrap().insert(id, session.clone());
        self.start_threads(&session, true)?;
        Ok((id, pid))
    }

    fn start_threads(self: &Arc<Self>, session: &Arc<Session>, wait: bool) -> io::Result<()> {
        let id = session.id;
        let (pump, me) = (session.clone(), self.clone());
        self.quiesce.pump_started();
        if let Err(e) = std::thread::Builder::new().name(format!("pty-{id}")).spawn(move || {
            pump_output(&pump, &me.quiesce);
            me.quiesce.pump_ended();
        }) {
            self.quiesce.pump_ended();
            return Err(e);
        }
        if wait {
            let (waiter, me) = (session.clone(), self.clone());
            std::thread::Builder::new().name(format!("wait-{id}")).spawn(move || {
                let status = wait_exit_status(waiter.pid, &me.gate);
                let mut st = waiter.state.lock().unwrap();
                st.exited = Some(status);
                let frame = Frame::Control(Control::Exited { id: waiter.id, status }).encode();
                st.subs.retain(|c| c.send_raw(&frame).is_ok());
            })?;
        }
        Ok(())
    }

    fn get(&self, id: u64) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(&id).cloned()
    }

    fn close(&self, id: u64) -> bool {
        let _gate = self.gate.read().unwrap();
        let Some(s) = self.sessions.lock().unwrap().remove(&id) else {
            return false;
        };
        if let Some(u) = &s.uuid {
            self.parks.lock().unwrap().remove(u);
        }
        let mut st = s.state.lock().unwrap();
        if st.exited.is_none() {
            unsafe { libc::killpg(s.pid, libc::SIGHUP) };
        }
        st.ring.wipe();
        st.subs.clear();
        true
    }

    /// Serves one client connection until it closes. `trusted` = the peer gate passed.
    pub fn serve(self: &Arc<Self>, stream: UnixStream) {
        muya_proto::tune_link(std::os::fd::AsRawFd::as_raw_fd(&stream));
        let _ = stream.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT));
        let Ok(reader) = stream.try_clone() else {
            return;
        };
        let client = Arc::new(Client {
            out: Mutex::new(stream),
        });
        let mut reader = reader;
        let mut dec = Decoder::default();
        let mut buf = vec![0u8; 64 * 1024];
        let mut greeted = false;
        let mut role = Role::Muyad;
        let mut announced = 0u16;
        let conn = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let mut sweep = ParkSweep { daemon: self, conn, muyad: false };
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            dec.push(&buf[..n]);
            loop {
                let frame = match dec.next_frame() {
                    Ok(Some(f)) => f,
                    Ok(None) => break,
                    // A message this build does not know (a peer of another major, AC19): the frame
                    // was consumed whole, so the stream is still in step. Answer and carry on.
                    Err(muya_proto::DecodeError::Json(why)) if greeted => {
                        let _ = client.send(&error(ErrorCode::BadRequest, &format!("unknown message: {why}")));
                        continue;
                    }
                    Err(e) => {
                        let _ =
                            client.send(&error(ErrorCode::BadRequest, &format!("bad frame: {e}")));
                        return;
                    }
                };
                if !greeted {
                    let Frame::Control(hello) = &frame else {
                        return;
                    };
                    let reply = muya_proto::negotiate_with(hello, &self.build, || self.live_sessions());
                    let ok = matches!(reply, Control::Welcome { .. })
                        && matches!(
                            hello,
                            Control::Hello {
                                role: Role::Muyad | Role::Muyactl,
                                ..
                            }
                        );
                    let reply = if matches!(reply, Control::Welcome { .. }) && !ok {
                        Control::Error {
                            code: ErrorCode::Refused,
                            message: "ptyd serves muyad only".into(),
                            detail: None,
                        }
                    } else {
                        reply
                    };
                    let _ = client.send(&Frame::Control(reply));
                    if !ok {
                        return;
                    }
                    greeted = true;
                    announced = muya_proto::hello_minor(hello);
                    if let Control::Hello { role: r, .. } = hello {
                        role = *r;
                    }
                    sweep.muyad = role == Role::Muyad;
                    continue;
                }
                if let Frame::Control(c) = &frame
                    && let Some(refusal) = muya_proto::needs_minor(c, announced)
                {
                    let _ = client.send(&Frame::Control(refusal));
                    continue;
                }
                if matches!(frame, Frame::Control(Control::Upgrade | Control::Handoff { .. })) && role == Role::Muyad {
                    self.interrupt_probes();
                }
                if let Frame::Control(Control::FolderProbe { folder }) = &frame {
                    match self.begin_folder_probe(&client, role, conn, folder) {
                        Err(refusal) => {
                            let _ = client.send(&refusal);
                        }
                        Ok(start) => {
                            // The Ok goes out before any result frame can: the listing starts only after it.
                            let _ = client.send(&Frame::Control(Control::Ok));
                            if start {
                                self.run_folder_probe(&client, conn, folder);
                            }
                        }
                    }
                    continue;
                }
                if matches!(frame, Frame::Control(Control::Upgrade)) {
                    self.upgrade(&client, role);
                    continue;
                }
                if let Frame::Control(Control::Handoff { exe, cdhash }) = &frame {
                    self.handoff(&client, role, exe, cdhash.as_deref());
                    continue;
                }
                if let Frame::Control(c @ (Control::Park { .. } | Control::Unpark { .. })) = &frame {
                    let _ = client.send(&self.park(c, role, conn));
                    continue;
                }
                if self.handle(&client, frame).is_err() {
                    return;
                }
            }
        }
    }

    /// Validates a `FolderProbe` and registers it as pending. `Ok(true)`: start the listing; `Ok(false)`: this
    /// connection already waits for that folder (the result frame is idempotent per folder).
    fn begin_folder_probe(&self, client: &Arc<Client>, role: Role, conn: u64, folder: &str) -> Result<bool, Frame> {
        if role != Role::Muyad {
            return Err(error(ErrorCode::BadRequest, "only muyad probes folders"));
        }
        if !muya_proto::PROBE_FOLDERS.contains(&folder) {
            return Err(error(ErrorCode::BadRequest, "folder must be documents, desktop or downloads"));
        }
        let mut pending = self.pending_probes.lock().unwrap();
        if pending.iter().any(|p| p.conn == conn && p.folder == folder) {
            return Ok(false);
        }
        pending.push(PendingProbe { conn, folder: folder.to_owned(), client: client.clone() });
        Ok(true)
    }

    /// The listing blocks for as long as the macOS dialog is up, so it has its own thread; session I/O,
    /// `Spawn`, `List`, `Handoff` and `Upgrade` are served meanwhile.
    fn run_folder_probe(self: &Arc<Self>, client: &Arc<Client>, conn: u64, folder: &str) {
        let (d, client, folder) = (self.clone(), client.clone(), folder.to_owned());
        std::thread::spawn(move || {
            let probes = d.probes.0.lock().unwrap().clone();
            let status = probes.probe(&folder);
            d.finish_probe(&client, conn, &folder, status.as_str());
        });
    }

    fn finish_probe(&self, client: &Arc<Client>, conn: u64, folder: &str, status: &str) {
        let mine = {
            let mut pending = self.pending_probes.lock().unwrap();
            pending.iter().position(|p| p.conn == conn && p.folder == folder && Arc::ptr_eq(&p.client, client)).map(|i| pending.remove(i))
        };
        if let Some(p) = mine {
            let _ = p.client.send(&Frame::Control(Control::FolderProbeResult {
                folder: p.folder,
                status: status.to_owned(),
                bundle_id: BUNDLE_ID.to_owned(),
            }));
        }
    }

    /// Before `Upgrade` or `Handoff` acts: every pending probe is answered `interrupted` (the dialog may stay up and
    /// macOS still records the answer; the new image knows nothing of this probe).
    fn interrupt_probes(&self) {
        let all: Vec<PendingProbe> = std::mem::take(&mut *self.pending_probes.lock().unwrap());
        for p in all {
            let _ = p.client.send(&Frame::Control(Control::FolderProbeResult {
                folder: p.folder,
                status: "interrupted".into(),
                bundle_id: BUNDLE_ID.to_owned(),
            }));
        }
    }

    /// P1.7: the snapshot is opaque here; bounded per session and dropped with the session or after the next link.
    fn park(&self, c: &Control, role: Role, conn: u64) -> Frame {
        if role != Role::Muyad {
            return error(ErrorCode::BadRequest, "only muyad parks snapshots");
        }
        let has = |u: &str| self.sessions.lock().unwrap().values().any(|s| s.uuid.as_deref() == Some(u));
        match c {
            Control::Park { uuid, seq, snapshot } => {
                if !has(uuid) {
                    return error(ErrorCode::NoSuchSession, "no session with this uuid");
                }
                if snapshot.len() / 4 * 3 > PARK_MAX_BYTES + 3 {
                    return error(ErrorCode::TooLarge, &format!("a parked snapshot is at most {PARK_MAX_BYTES} bytes"));
                }
                let Some(data) = muya_proto::b64_decode(snapshot) else { return error(ErrorCode::BadRequest, "snapshot is not base64") };
                if data.len() > PARK_MAX_BYTES {
                    return error(ErrorCode::TooLarge, &format!("a parked snapshot is at most {PARK_MAX_BYTES} bytes"));
                }
                self.parks.lock().unwrap().insert(uuid.clone(), ParkSlot { seq: *seq, data, conn });
                Frame::Control(Control::Ok)
            }
            Control::Unpark { uuid } => match self.parks.lock().unwrap().remove(uuid) {
                Some(p) => Frame::Control(Control::Parked { seq: p.seq, snapshot: muya_proto::b64_encode(&p.data) }),
                None if has(uuid) => Frame::Control(Control::NotParked),
                None => error(ErrorCode::NoSuchSession, "no session with this uuid"),
            },
            _ => error(ErrorCode::BadRequest, "unexpected message"),
        }
    }

    #[doc(hidden)]
    pub fn parked_count(&self) -> usize {
        self.parks.lock().unwrap().len()
    }

    /// `Upgrade` (muyad only): ends every session (SIGHUP to its group, ring wiped), answers with the
    /// list that was running, then hands over to `on_upgrade` (exit -> launchd starts the new build).
    fn upgrade(&self, client: &Arc<Client>, role: Role) {
        if role != Role::Muyad {
            let _ = client.send(&error(ErrorCode::BadRequest, "only muyad restarts ptyd"));
            return;
        }
        let plan = self.live_sessions();
        let ids: Vec<u64> = plan.iter().map(|s| s.id).collect();
        for id in ids {
            self.close(id);
        }
        let _ = client.send(&Frame::Control(Control::Upgrading { plan, ptyd_restarting: true }));
        if let Some(f) = self.on_upgrade.get() {
            f();
        }
    }

    fn handle(self: &Arc<Self>, client: &Arc<Client>, frame: Frame) -> io::Result<()> {
        let reply = match frame {
            Frame::Input { session, data } => {
                if let Some(s) = self.get(session) {
                    let _ = s.write_input(&data);
                }
                return Ok(());
            }
            Frame::Output { .. } => error(ErrorCode::BadRequest, "clients do not send output"),
            Frame::Control(c) => match c {
                Control::Spawn {
                    argv,
                    cwd,
                    env,
                    cols,
                    rows,
                    uuid,
                } => match self.spawn_with_uuid(&argv, &cwd, &env, cols, rows, uuid.as_deref()) {
                    Ok((id, pid)) => Frame::Control(Control::Spawned { id, pid }),
                    Err(e) if matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::AlreadyExists) => {
                        error(ErrorCode::BadRequest, &format!("spawn: {e}"))
                    }
                    Err(e) => error(ErrorCode::Internal, &format!("spawn: {e}")),
                },
                Control::List => {
                    let sessions = self
                        .sessions
                        .lock()
                        .unwrap()
                        .values()
                        .map(|s| s.info())
                        .collect();
                    Frame::Control(Control::Sessions { sessions })
                }
                Control::Attach { id } => {
                    let Some(s) = self.get(id) else {
                        return client.send(&error(ErrorCode::NoSuchSession, "no such session"));
                    };
                    // Header, ring and subscription under one lock: no gap, no duplicate.
                    let mut st = s.state.lock().unwrap();
                    client.send(&Frame::Control(Control::Attached {
                        id,
                        start_seq: st.ring.start,
                        end_seq: st.ring.end(),
                        modes: st.tracker.restore_sequence(),
                    }))?;
                    for f in muya_proto::output_frames(id, st.ring.start, &st.ring.contents()) {
                        client.send(&f)?;
                    }
                    if let Some(status) = st.exited {
                        client.send(&Frame::Control(Control::Exited { id, status }))?;
                    }
                    st.subs.push(client.clone());
                    return Ok(());
                }
                Control::Resize { id, cols, rows } => match self.get(id) {
                    Some(s) => {
                        let _gate = self.gate.read().unwrap();
                        s.set_size(cols, rows);
                        Frame::Control(Control::Ok)
                    }
                    None => error(ErrorCode::NoSuchSession, "no such session"),
                },
                Control::Resync { id } => match self.get(id) {
                    Some(s) => {
                        let _gate = self.gate.read().unwrap();
                        // Jiggle the size: TUIs repaint on SIGWINCH (Faz 0 S4 resync).
                        let (cols, rows) = {
                            let st = s.state.lock().unwrap();
                            (st.cols, st.rows)
                        };
                        s.set_size(cols, rows.saturating_sub(1).max(1));
                        std::thread::sleep(Duration::from_millis(30));
                        s.set_size(cols, rows);
                        Frame::Control(Control::Ok)
                    }
                    None => error(ErrorCode::NoSuchSession, "no such session"),
                },
                Control::Signal { id, signal } => match self.get(id) {
                    Some(s) => {
                        unsafe { libc::killpg(s.pid, signal) };
                        Frame::Control(Control::Ok)
                    }
                    None => error(ErrorCode::NoSuchSession, "no such session"),
                },
                Control::Close { id } => match self.close(id) {
                    true => Frame::Control(Control::Ok),
                    false => error(ErrorCode::NoSuchSession, "no such session"),
                },
                _ => error(ErrorCode::BadRequest, "unexpected message"),
            },
        };
        client.send(&reply)
    }

    /// HandoffStarting goes out before the exec because nothing can be sent after a successful one; a failed exec
    /// therefore answers a second time on the same connection.
    fn handoff(self: &Arc<Self>, client: &Arc<Client>, role: Role, exe: &str, cdhash: Option<&str>) {
        let refuse = |reason: HandoffRefusal, detail: String| {
            eprintln!("muya-ptyd: handoff to {exe} refused: {reason:?}: {detail}");
            let _ = client.send(&Frame::Control(Control::HandoffRefused { reason, detail }));
        };
        if role != Role::Muyad {
            let _ = client.send(&error(ErrorCode::BadRequest, "only muyad hands ptyd off"));
            return;
        }
        if self.handing_off.swap(true, Ordering::SeqCst) {
            return refuse(HandoffRefusal::Busy, "a handoff is already under way".into());
        }
        let result = self.prepare_handoff(exe, cdhash);
        let prepared = match result {
            Ok(p) => p,
            Err((reason, detail)) => {
                self.handing_off.store(false, Ordering::SeqCst);
                return refuse(reason, detail);
            }
        };
        let _ = client.send(&Frame::Control(Control::HandoffStarting { sessions: prepared.sessions as u32, schema: prepared.schema }));
        #[cfg(feature = "test-hooks")]
        let (exec_path, pause) = {
            let h = self.hooks.lock().unwrap();
            (h.exec_path.clone().unwrap_or_else(|| exe.to_owned()), h.pause)
        };
        #[cfg(not(feature = "test-hooks"))]
        let exec_path = exe.to_owned();
        #[cfg(feature = "test-hooks")]
        std::thread::sleep(pause);
        eprintln!("muya-ptyd: handing off {} sessions to {exe} (schema {})", prepared.sessions, prepared.schema);
        let failure = if !prepared.target.unchanged() {
            format!("{exe} was replaced after it was validated; not exec'd")
        } else {
            let rc = match std::ffi::CString::new(exec_path.as_str()) {
                Ok(exe_c) => {
                    let argv = [exe_c.clone(), c"--resume-handoff".to_owned(), std::ffi::CString::new(prepared.shm.fd().to_string()).unwrap()];
                    handoff::exec_in_place(&exe_c, &argv, &prepared.inherit)
                }
                Err(_) => libc::EINVAL,
            };
            format!("exec {exec_path}: {}", io::Error::from_raw_os_error(rc))
        };
        drop(prepared);
        self.handing_off.store(false, Ordering::SeqCst);
        refuse(HandoffRefusal::ExecFailed, failure);
    }

    /// Everything that can still be undone happens here, so any refusal leaves every session untouched.
    fn prepare_handoff(self: &Arc<Self>, exe: &str, cdhash: Option<&str>) -> Result<Prepared<'_>, (HandoffRefusal, String)> {
        use HandoffRefusal::*;
        let (listener_fd, socket_path) = self.listener.lock().unwrap().clone().ok_or((Busy, "no listener to hand over".to_owned()))?;
        let team = muya_peer::own_team();
        let path = std::path::Path::new(exe);
        if !path.is_absolute() {
            return Err((NotSigned, "the target is not an absolute path".into()));
        }
        // D11: own_team() is also None on any signing-API error, so only a build that never ships may read None as unsigned.
        #[cfg(not(any(debug_assertions, feature = "test-hooks")))]
        if team.is_none() {
            return Err((NotSigned, "no Team ID could be read from this build's signature, so no target can be checked".into()));
        }
        let pinned = match cdhash {
            Some(h) => Some(muya_proto::unhex(h).and_then(|v| <[u8; 20]>::try_from(v).ok()).ok_or((CdhashMismatch, "malformed cdhash".to_owned()))?),
            None => None,
        };
        let expected = match (muya_peer::static_cdhash(path, muya_peer::PTYD_ID, team.as_deref()), &team) {
            (Ok(h), _) => {
                if pinned.is_some_and(|p| p != h) {
                    return Err((CdhashMismatch, "the target's cdhash is not the one muyad pinned".into()));
                }
                Some(h)
            }
            (Err(e), Some(_)) => return Err((NotSigned, e)),
            #[cfg(any(debug_assertions, feature = "test-hooks"))]
            (Err(_), None) => pinned,
            #[cfg(not(any(debug_assertions, feature = "test-hooks")))]
            (Err(e), None) => return Err((NotSigned, e)),
        };
        let target = handoff::Target::open(exe).map_err(|e| (ProbeFailed, format!("open: {e}")))?;
        let unchanged = |step: &str| match target.unchanged() {
            true => Ok(()),
            false => Err((CdhashMismatch, format!("the target file was replaced before the {step}"))),
        };
        let child_error = |reason: HandoffRefusal| move |e: handoff::ChildError| match e {
            handoff::ChildError::Image(why) => (CdhashMismatch, why),
            e => (reason, e.to_string()),
        };
        unchanged("probe")?;
        let probe = handoff::run_child(exe, &["--handoff-probe"], None, handoff::PROBE_TIMEOUT, expected.as_ref()).map_err(child_error(ProbeFailed))?;
        let range = match probe.status {
            Some(0) => handoff::parse_probe(&probe.output).ok_or((ProbeFailed, format!("unreadable answer {:?}", probe.output.lines().next())))?,
            Some(s) => return Err((ProbeFailed, format!("exit status {s}"))),
            None => return Err((ProbeFailed, format!("no answer within {:?}", handoff::PROBE_TIMEOUT))),
        };
        let schema = handoff::choose_schema((handoff::SCHEMA_MIN, handoff::SCHEMA_MAX), range)
            .ok_or((SchemaMismatch, format!("target reads schemas {}-{}, this build writes {}-{}", range.0, range.1, handoff::SCHEMA_MIN, handoff::SCHEMA_MAX)))?;

        let gate = self.gate.write().unwrap();
        let handlers = handoff::async_signal_handlers();
        if !handlers.is_empty() {
            return Err((Busy, format!("asynchronous signal handlers installed for {handlers:?} (AS1)")));
        }
        if !self.quiesce.park_all(Duration::from_secs(2)) {
            return Err((Busy, "output pumps did not park".into()));
        }
        let parked = Parked(&self.quiesce);
        let blob = self.snapshot(schema, expected, listener_fd, &socket_path);
        #[cfg(feature = "test-hooks")]
        let header_schema = self.hooks.lock().unwrap().force_schema.unwrap_or(schema);
        #[cfg(not(feature = "test-hooks"))]
        let header_schema = schema;
        let bytes = handoff::encode(&blob, header_schema);
        let shm = handoff::ShmBlob::create(&bytes).map_err(|e| (Busy, format!("shared memory: {e}")))?;
        drop(bytes);
        unchanged("verify")?;
        let verify = handoff::run_child(exe, &["--handoff-verify", "3"], Some(shm.fd()), handoff::VERIFY_TIMEOUT, expected.as_ref()).map_err(child_error(VerifyFailed))?;
        match verify.status {
            Some(0) => {}
            Some(s) => return Err((VerifyFailed, format!("exit status {s}: {}", verify.output.trim()))),
            None => return Err((VerifyFailed, format!("no answer within {:?}", handoff::VERIFY_TIMEOUT))),
        }
        // The cdhash the child prints is its own claim; run_child already checked the kernel's.
        let (v_schema, v_sessions, _) = handoff::parse_verify(&verify.output).ok_or((VerifyFailed, format!("unreadable answer {:?}", verify.output.trim())))?;
        if v_schema != schema || v_sessions != blob.sessions.len() {
            return Err((VerifyFailed, format!("verify read schema {v_schema} / {v_sessions} sessions")));
        }
        let mut inherit = vec![0, 1, 2, listener_fd, shm.fd()];
        inherit.extend(blob.sessions.iter().map(|s| s.master_fd));
        Ok(Prepared { _gate: gate, _parked: parked, shm, target, inherit, sessions: blob.sessions.len(), schema })
    }

    fn snapshot(&self, schema: u16, cdhash: Option<[u8; 20]>, listener_fd: RawFd, socket_path: &str) -> handoff::Blob {
        let sessions = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .map(|s| {
                let st = s.state.lock().unwrap();
                handoff::BlobSession {
                    id: s.id,
                    pid: s.pid,
                    master_fd: s.master.as_raw_fd(),
                    cols: st.cols,
                    rows: st.rows,
                    exited: st.exited,
                    uuid: s.uuid.clone(),
                    cwd: s.cwd.clone(),
                    ring_start: st.ring.start,
                    ring: st.ring.contents(),
                    tracker: st.tracker.clone(),
                }
            })
            .collect();
        handoff::Blob {
            schema,
            writer_pid: std::process::id() as i32,
            cdhash,
            listener_fd,
            socket_path: socket_path.to_owned(),
            next_id: self.next_id.load(Ordering::SeqCst),
            build: self.build.clone(),
            sessions,
        }
    }

    /// P1.4: the caller has checked writer pid and cdhash; a descriptor that is not an inherited terminal fails the
    /// resume, because serving a session on a wrong fd would mix terminals.
    pub fn resume(blob: &handoff::Blob, build: &str) -> io::Result<Arc<Self>> {
        let me = Self::new(build);
        me.next_id.store(blob.next_id, Ordering::SeqCst);
        if unsafe { libc::fcntl(blob.listener_fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::other(format!("listener fd {} was not inherited", blob.listener_fd)));
        }
        me.set_listener(blob.listener_fd, &blob.socket_path);
        let mut table = BTreeMap::new();
        for s in &blob.sessions {
            if unsafe { libc::fcntl(s.master_fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 || unsafe { libc::isatty(s.master_fd) } != 1 {
                return Err(io::Error::other(format!("session {}: fd {} is not an inherited terminal", s.id, s.master_fd)));
            }
            let ring = Ring::restore(s.ring_start, &s.ring).ok_or_else(|| io::Error::other("ring too large"))?;
            let session = Arc::new(Session {
                id: s.id,
                pid: s.pid,
                cwd: s.cwd.clone(),
                uuid: s.uuid.clone(),
                master: unsafe { OwnedFd::from_raw_fd(s.master_fd) },
                state: Mutex::new(SessionState { ring, tracker: s.tracker.clone(), subs: Vec::new(), exited: s.exited, cols: s.cols, rows: s.rows }),
            });
            table.insert(s.id, session);
        }
        *me.sessions.lock().unwrap() = table.clone();
        for s in table.values() {
            let exited = s.state.lock().unwrap().exited.is_some();
            me.start_threads(s, !exited)?;
        }
        Ok(me)
    }
}

/// When a muyad link ends, parks another link left are dropped: that link was "the next link" (D14 bound).
struct ParkSweep<'a> {
    daemon: &'a Daemon,
    conn: u64,
    muyad: bool,
}

impl Drop for ParkSweep<'_> {
    fn drop(&mut self) {
        if self.muyad {
            self.daemon.parks.lock().unwrap().retain(|_, p| p.conn == self.conn);
        }
    }
}

/// Dropping it (the exec failed) un-parks the pumps and opens the gate again.
struct Prepared<'a> {
    _gate: std::sync::RwLockWriteGuard<'a, ()>,
    _parked: Parked<'a>,
    shm: handoff::ShmBlob,
    target: handoff::Target,
    inherit: Vec<RawFd>,
    sessions: usize,
    schema: u16,
}

struct Parked<'a>(&'a Quiesce);

impl Drop for Parked<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn error(code: ErrorCode, message: &str) -> Frame {
    Frame::Control(Control::Error {
        code,
        message: message.to_owned(),
        detail: None,
    })
}

fn pump_output(s: &Session, q: &Quiesce) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        q.checkpoint();
        let mut fds = [
            libc::pollfd { fd: s.master.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: q.wake_r.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if r < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        // A quiesce request wins over pending output: the bytes stay in the PTY for the next image.
        if fds[1].revents != 0 || fds[0].revents == 0 {
            if fds[1].revents != 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            continue;
        }
        let n = unsafe { libc::read(s.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if n <= 0 {
            return; // EIO once the child side is closed
        }
        let data = &buf[..n as usize];
        let mut st = s.state.lock().unwrap();
        let seq = st.ring.end();
        st.ring.push(data);
        st.tracker.feed(data);
        let frame = Frame::Output {
            session: s.id,
            seq,
            data: data.to_vec(),
        }
        .encode();
        st.subs.retain(|c| c.send_raw(&frame).is_ok());
    }
}

// macOS posix_spawn extensions missing from the libc crate.
const POSIX_SPAWN_SETSID: libc::c_short = 0x0400;
unsafe extern "C" {
    fn posix_spawn_file_actions_addchdir_np(actions: *mut libc::posix_spawn_file_actions_t, path: *const libc::c_char) -> libc::c_int;
}

/// Starts a session leader on the PTY slave with posix_spawn and POSIX_SPAWN_CLOEXEC_DEFAULT:
/// the child gets exactly stdin/stdout/stderr = the slave and nothing else. A fork-based spawn
/// let descriptors created concurrently by other threads (sockets, other sessions' PTY masters)
/// leak into sessions — on macOS FD_CLOEXEC is set only after a descriptor is created (found by
/// a muya-core test where a closed socket kept accepting). Signal dispositions are reset and the
/// mask cleared (an ignored SIGPIPE would otherwise survive exec).
fn spawn_session(helper: &std::path::Path, argv: &[String], cwd: &str, env: &[(String, String)], tty: &std::ffi::CStr) -> io::Result<i32> {
    use std::ffi::CString;
    let cstr = |s: &str| CString::new(s).map_err(|_| io::Error::other("NUL in argument"));
    // The program is started through this same binary (`muya-ptyd --exec-with-ctty -- argv...`): on macOS the child
    // of posix_spawn(SETSID) does not get a controlling terminal by merely having the slave on fd 0 (tpgid 0: no job
    // control, and no SIGWINCH after a resize, so full-screen programs such as Claude kept the width they started with).
    // The helper is the session leader: it claims the tty explicitly (TIOCSCTTY) and then execs the real program, so the
    // pid, argv and environment the program sees do not change.
    let exe_c = cstr(&helper.to_string_lossy())?;
    let mut argv_c: Vec<CString> = vec![exe_c.clone(), cstr("--exec-with-ctty")?];
    for a in argv {
        argv_c.push(cstr(a)?);
    }
    let env_c: Vec<CString> = env.iter().map(|(k, v)| cstr(&format!("{k}={v}"))).collect::<io::Result<_>>()?;
    let mut argv_p: Vec<*mut libc::c_char> = argv_c.iter().map(|c| c.as_ptr() as *mut _).collect();
    argv_p.push(std::ptr::null_mut());
    let mut env_p: Vec<*mut libc::c_char> = env_c.iter().map(|c| c.as_ptr() as *mut _).collect();
    env_p.push(std::ptr::null_mut());
    let cwd_c = cstr(cwd)?;
    unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        let mut acts: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        libc::posix_spawnattr_init(&mut attr);
        libc::posix_spawn_file_actions_init(&mut acts);
        let flags = POSIX_SPAWN_SETSID | libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short | libc::POSIX_SPAWN_SETSIGDEF as libc::c_short | libc::POSIX_SPAWN_SETSIGMASK as libc::c_short;
        libc::posix_spawnattr_setflags(&mut attr, flags);
        let mut all: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::posix_spawnattr_setsigdefault(&mut attr, &all);
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::posix_spawnattr_setsigmask(&mut attr, &none);
        libc::posix_spawn_file_actions_addopen(&mut acts, 0, tty.as_ptr(), libc::O_RDWR, 0);
        libc::posix_spawn_file_actions_adddup2(&mut acts, 0, 1);
        libc::posix_spawn_file_actions_adddup2(&mut acts, 0, 2);
        posix_spawn_file_actions_addchdir_np(&mut acts, cwd_c.as_ptr());
        let mut pid: libc::pid_t = 0;
        let rc = libc::posix_spawn(&mut pid, exe_c.as_ptr(), &acts, &attr, argv_p.as_ptr(), env_p.as_ptr());
        libc::posix_spawn_file_actions_destroy(&mut acts);
        libc::posix_spawnattr_destroy(&mut attr);
        if rc != 0 {
            return Err(step("start the program", io::Error::from_raw_os_error(rc)));
        }
        Ok(pid)
    }
}

/// macOS can fail to open a terminal with its internal code -6 (ERECYCLE, "look it up again") when separate programs
/// open one at the same moment; the next try works. Every error is tried again: six tries take about 31 ms.
fn retry_open<T>(mut open: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for wait in [1, 2, 4, 8, 16] {
        if let Ok(t) = open() {
            return Ok(t);
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
    open()
}

#[cfg(test)]
mod retry_open_tests {
    use super::*;

    #[test]
    fn a_passing_fault_is_tried_again() {
        let mut n = 0;
        let r = retry_open(|| {
            n += 1;
            if n < 3 { Err(io::Error::from_raw_os_error(-6)) } else { Ok(n) }
        });
        assert_eq!(r.unwrap(), 3);
    }

    #[test]
    fn a_lasting_fault_is_reported_after_six_tries() {
        let mut n = 0;
        let r = retry_open(|| -> io::Result<()> {
            n += 1;
            Err(io::Error::from_raw_os_error(libc::ENXIO))
        });
        assert_eq!((r.unwrap_err().raw_os_error(), n), (Some(libc::ENXIO), 6));
    }
}

/// Says which step failed; the kind stays, so the caller still tells a bad request from a fault.
fn step(what: &str, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{what}: {e}"))
}

/// D21: observe the exit with WNOWAIT and reap only under the shared gate, so a thread killed by the exec never takes
/// the status with it (the new image reaps). -1 = unknown (ECHILD: already reaped elsewhere).
fn wait_exit_status(pid: i32, gate: &RwLock<()>) -> i32 {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if r == 0 {
            break;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return -1;
        }
    }
    let _gate = gate.read().unwrap();
    let mut status = 0;
    loop {
        let r = unsafe { libc::waitpid(pid, &mut status, 0) };
        if r == pid {
            break;
        }
        if r < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return -1;
        }
    }
    if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else if libc::WIFSIGNALED(status) { 128 + libc::WTERMSIG(status) } else { -1 }
}
