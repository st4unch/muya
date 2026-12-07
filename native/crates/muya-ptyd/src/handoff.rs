//! In-place handoff of muya-ptyd (PRD update-keeps-sessions P1.2-P1.4): the blob travels in unlinked shared memory
//! because it holds terminal output, which must never reach a named file (D2, AC14).

use crate::ring::RING_BYTES;
use crate::tracker::ModeTracker;
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

pub const MAGIC: &[u8; 8] = b"MUYAHND\0";
pub const HEADER_LEN: usize = 40;
/// Every schema a release reads keeps a checked-in fixture (tests/handoff-corpus), so later builds stay able to read it.
pub const SCHEMA_MIN: u16 = 1;
pub const SCHEMA_MAX: u16 = 1;

pub const PROBE_PREFIX: &str = "muya-handoff schemas";
pub const VERIFY_PREFIX: &str = "muya-handoff verified";

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
pub const VERIFY_TIMEOUT: Duration = Duration::from_secs(5);
pub const EXEC_TRIES: u32 = 3;
pub const EXEC_RETRY_GAP: Duration = Duration::from_millis(50);

const TAG_RING: u16 = 1;
const TAG_TRACKER: u16 = 2;
/// Upper bound on sessions a blob may declare; far above any real count, it only stops a hostile length.
const MAX_SESSIONS: u32 = 1 << 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobSession {
    pub id: u64,
    pub pid: i32,
    pub master_fd: i32,
    pub cols: u16,
    pub rows: u16,
    pub exited: Option<i32>,
    pub uuid: Option<String>,
    pub cwd: String,
    pub ring_start: u64,
    pub ring: Vec<u8>,
    pub tracker: ModeTracker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub schema: u16,
    pub writer_pid: i32,
    pub cdhash: Option<[u8; 20]>,
    pub listener_fd: i32,
    pub socket_path: String,
    pub next_id: u64,
    pub build: String,
    pub sessions: Vec<BlobSession>,
}

/// FNV-1a 64: detects a torn or truncated blob. The object is private to this process tree (unlinked, inherited),
/// so integrity against accident is the goal, not against a forger.
pub fn checksum(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn choose_schema(writer: (u16, u16), reader: (u16, u16)) -> Option<u16> {
    let (lo, hi) = (writer.0.max(reader.0), writer.1.min(reader.1));
    (lo <= hi).then_some(hi)
}

fn put_str(o: &mut Vec<u8>, s: &str) {
    o.extend((s.len() as u32).to_be_bytes());
    o.extend(s.as_bytes());
}

fn put_section(o: &mut Vec<u8>, tag: u16, data: &[u8]) {
    o.extend(tag.to_be_bytes());
    o.extend((data.len() as u32).to_be_bytes());
    o.extend(data);
}

/// A writer writes down to the reader's highest schema (AC52); only schema 1 exists, so its body is always written.
pub fn encode(blob: &Blob, schema: u16) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(blob.writer_pid.to_be_bytes());
    match &blob.cdhash {
        Some(h) => {
            body.push(20);
            body.extend(h);
        }
        None => body.push(0),
    }
    body.extend(blob.listener_fd.to_be_bytes());
    put_str(&mut body, &blob.socket_path);
    body.extend(blob.next_id.to_be_bytes());
    put_str(&mut body, &blob.build);
    body.extend((blob.sessions.len() as u32).to_be_bytes());
    for s in &blob.sessions {
        let mut core = Vec::new();
        core.extend(s.id.to_be_bytes());
        core.extend(s.pid.to_be_bytes());
        core.extend(s.master_fd.to_be_bytes());
        core.extend(s.cols.to_be_bytes());
        core.extend(s.rows.to_be_bytes());
        core.push(s.exited.is_some() as u8);
        core.extend(s.exited.unwrap_or(0).to_be_bytes());
        put_str(&mut core, s.uuid.as_deref().unwrap_or(""));
        put_str(&mut core, &s.cwd);
        core.extend(s.ring_start.to_be_bytes());
        core.extend((s.ring_start + s.ring.len() as u64).to_be_bytes());
        body.extend((core.len() as u32).to_be_bytes());
        body.extend(core);
        body.extend(2u16.to_be_bytes());
        put_section(&mut body, TAG_RING, &s.ring);
        put_section(&mut body, TAG_TRACKER, &s.tracker.to_bytes());
    }
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.extend(MAGIC);
    out.extend(schema.to_be_bytes());
    out.extend(0u16.to_be_bytes());
    out.extend((HEADER_LEN as u32).to_be_bytes());
    out.extend(((HEADER_LEN + body.len()) as u64).to_be_bytes());
    out.extend(checksum(&body).to_be_bytes());
    out.extend(0u64.to_be_bytes());
    out.extend(body);
    out
}

struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.b.len() < n {
            return Err(format!("truncated: needed {n} bytes, {} left", self.b.len()));
        }
        let (h, t) = self.b.split_at(n);
        self.b = t;
        Ok(h)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn str(&mut self, max: usize) -> Result<String, String> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(format!("string of {n} bytes over its bound {max}"));
        }
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "string is not UTF-8".into())
    }
}

/// `mapped` bounds the declared length first: the shm mapping is page-rounded, so its size alone proves nothing (AC8 f).
pub fn decode(bytes: &[u8], mapped: usize) -> Result<Blob, String> {
    if bytes.len() < HEADER_LEN {
        return Err("shorter than the header".into());
    }
    let mut h = Reader { b: &bytes[..HEADER_LEN] };
    if h.take(8)? != MAGIC {
        return Err("bad magic".into());
    }
    let schema = h.u16()?;
    let _flags = h.u16()?;
    let header_len = h.u32()? as usize;
    let total = h.u64()?;
    let sum = h.u64()?;
    if total > mapped as u64 || total > bytes.len() as u64 {
        return Err(format!("declared length {total} exceeds the mapping of {mapped} bytes"));
    }
    if !(SCHEMA_MIN..=SCHEMA_MAX).contains(&schema) {
        return Err(format!("schema {schema} is not one this build reads ({SCHEMA_MIN}-{SCHEMA_MAX})"));
    }
    if header_len != HEADER_LEN || (total as usize) < HEADER_LEN {
        return Err(format!("header length {header_len} / total {total} invalid for schema {schema}"));
    }
    let body = &bytes[HEADER_LEN..total as usize];
    if checksum(body) != sum {
        return Err("checksum mismatch".into());
    }
    let mut r = Reader { b: body };
    let writer_pid = r.i32()?;
    let cdhash = match r.u8()? {
        0 => None,
        20 => Some(r.take(20)?.try_into().unwrap()),
        n => return Err(format!("cdhash of {n} bytes")),
    };
    let listener_fd = r.i32()?;
    let socket_path = r.str(4096)?;
    let next_id = r.u64()?;
    let build = r.str(256)?;
    let n = r.u32()?;
    if n > MAX_SESSIONS {
        return Err(format!("{n} sessions declared"));
    }
    let mut sessions = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let core_len = r.u32()? as usize;
        let mut c = Reader { b: r.take(core_len)? };
        let id = c.u64()?;
        let pid = c.i32()?;
        let master_fd = c.i32()?;
        let cols = c.u16()?;
        let rows = c.u16()?;
        let has_exit = c.u8()?;
        let status = c.i32()?;
        let exited = match has_exit {
            0 => None,
            1 => Some(status),
            _ => return Err("bad exit flag".into()),
        };
        let uuid = Some(c.str(64)?).filter(|u| !u.is_empty());
        if let Some(u) = &uuid
            && !muya_proto::is_uuid(u)
        {
            return Err(format!("session {id}: malformed uuid"));
        }
        let cwd = c.str(4096)?;
        let ring_start = c.u64()?;
        let ring_end = c.u64()?;
        // A later schema may append to the core record; schema 1 has nothing after the ring window.
        if !c.b.is_empty() {
            return Err(format!("session {id}: {} unexpected bytes in the core record", c.b.len()));
        }
        if ring_end < ring_start || ring_end - ring_start > RING_BYTES as u64 {
            return Err(format!("session {id}: ring window {ring_start}..{ring_end} invalid"));
        }
        if pid <= 0 || master_fd < 0 || id == 0 || id >= next_id {
            return Err(format!("session {id}: pid {pid} / fd {master_fd} / id invalid"));
        }
        let (mut ring, mut tracker) = (None, None);
        for _ in 0..r.u16()? {
            let tag = r.u16()?;
            let len = r.u32()? as usize;
            let data = r.take(len)?;
            match tag {
                TAG_RING => ring = Some(data.to_vec()),
                TAG_TRACKER => tracker = Some(ModeTracker::from_bytes(data).ok_or(format!("session {id}: tracker unreadable"))?),
                _ => {}
            }
        }
        let ring = ring.ok_or(format!("session {id}: no ring section"))?;
        if ring.len() as u64 != ring_end - ring_start {
            return Err(format!("session {id}: ring section of {} bytes, window says {}", ring.len(), ring_end - ring_start));
        }
        let tracker = tracker.ok_or(format!("session {id}: no tracker section"))?;
        sessions.push(BlobSession { id, pid, master_fd, cols, rows, exited, uuid, cwd, ring_start, ring, tracker });
    }
    if !r.b.is_empty() {
        return Err(format!("{} trailing bytes", r.b.len()));
    }
    let (mut ids, mut fds) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    if !sessions.iter().all(|s| ids.insert(s.id) && fds.insert(s.master_fd)) || fds.contains(&listener_fd) {
        return Err("duplicate session id or descriptor".into());
    }
    Ok(Blob { schema, writer_pid, cdhash, listener_fd, socket_path, next_id, build, sessions })
}

/// macOS shm allows one `ftruncate` and no read/write, hence sized once and written through mmap.
pub struct ShmBlob {
    /// Read-only: the verify child and the new image can read the blob but never rewrite what was verified.
    fd: OwnedFd,
    /// Kept so the AC14 test can prove the name is already gone.
    pub name: String,
}

/// "/muya-ho-" plus 22 hex digits is PSHMNAMLEN (31): 88 bits that an observer cannot predict.
const SHM_NAME_RANDOM_BYTES: usize = 11;

impl ShmBlob {
    pub fn create(bytes: &[u8]) -> io::Result<Self> {
        let mut rnd = [0u8; SHM_NAME_RANDOM_BYTES];
        if unsafe { libc::getentropy(rnd.as_mut_ptr().cast(), rnd.len()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let name = format!("/muya-ho-{}", muya_proto::hex(&rnd));
        let cname = CString::new(name.clone()).unwrap();
        let open = |flags: libc::c_int| {
            let fd = unsafe { libc::shm_open(cname.as_ptr(), flags, 0o600 as libc::c_uint) };
            if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd) }) }
        };
        let rw = open(libc::O_RDWR | libc::O_CREAT | libc::O_EXCL)?;
        let ro = open(libc::O_RDONLY);
        // Unlinked before anything else can fail: a name left behind would let any process of the user open the blob.
        let unlinked = unlink_shm(&cname);
        let ro = ro?;
        unlinked?;
        set_cloexec(rw.as_raw_fd())?;
        set_cloexec(ro.as_raw_fd())?;
        if unsafe { libc::ftruncate(rw.as_raw_fd(), bytes.len().max(1) as libc::off_t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if !bytes.is_empty() {
            let map = Mapping::new(rw.as_raw_fd(), bytes.len(), true)?;
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), map.ptr.cast::<u8>(), bytes.len()) };
        }
        Ok(Self { fd: ro, name })
    }

    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

fn unlink_shm(name: &CStr) -> io::Result<()> {
    if unsafe { libc::shm_unlink(name.as_ptr()) } != 0 {
        return Err(io::Error::other(format!("shm_unlink: {}", io::Error::last_os_error())));
    }
    Ok(())
}

fn set_cloexec(fd: RawFd) -> io::Result<()> {
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(io::Error::other(format!("FD_CLOEXEC on fd {fd}: {}", io::Error::last_os_error())));
    }
    Ok(())
}

struct Mapping {
    ptr: *mut libc::c_void,
    len: usize,
}

impl Mapping {
    fn new(fd: RawFd, len: usize, write: bool) -> io::Result<Self> {
        let prot = if write { libc::PROT_READ | libc::PROT_WRITE } else { libc::PROT_READ };
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, libc::MAP_SHARED, fd, 0) };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { ptr, len })
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

pub fn read_fd(fd: RawFd) -> Result<Blob, String> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(format!("fd {fd}: {}", io::Error::last_os_error()));
    }
    let size = st.st_size as usize;
    if size < HEADER_LEN {
        return Err(format!("fd {fd}: object of {size} bytes"));
    }
    let map = Mapping::new(fd, size, false).map_err(|e| format!("fd {fd}: mmap: {e}"))?;
    let bytes = unsafe { std::slice::from_raw_parts(map.ptr.cast::<u8>(), size) };
    decode(bytes, size)
}

#[derive(Debug)]
pub struct ChildRun {
    pub output: String,
    /// `None`: killed at its deadline.
    pub status: Option<i32>,
}

unsafe extern "C" {
    fn posix_spawn_file_actions_addinherit_np(actions: *mut libc::posix_spawn_file_actions_t, fd: libc::c_int) -> libc::c_int;
    static environ: *const *mut libc::c_char;
}

#[derive(Debug)]
pub enum ChildError {
    Spawn(io::Error),
    /// The kernel loaded an image other than the pinned one; it was killed before its first instruction.
    Image(String),
}

impl std::fmt::Display for ChildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "spawn: {e}"),
            Self::Image(why) => f.write_str(why),
        }
    }
}

impl From<io::Error> for ChildError {
    fn from(e: io::Error) -> Self {
        Self::Spawn(e)
    }
}

/// D15: a child's own report of its cdhash proves nothing, so the kernel's is read while the child is still suspended.
fn admit(pid: libc::pid_t, pin: Option<&[u8; 20]>) -> Result<(), String> {
    let Some(pin) = pin else { return Ok(()) };
    let k = muya_peer::child_identity(pid);
    match k.cdhash {
        Some(h) if k.valid && &h == pin => Ok(()),
        Some(h) => Err(format!("the kernel loaded cdhash {} (valid: {}), not the pinned {}", muya_proto::hex(&h), k.valid, muya_proto::hex(pin))),
        None => Err("the kernel reports no cdhash for the child".into()),
    }
}

/// posix_spawn, not fork: this process is multi-threaded and a forked child could inherit another thread's locks.
/// With `pin`, the child runs only if the image the kernel loaded has that cdhash.
pub fn run_child(exe: &str, args: &[&str], pass_fd: Option<RawFd>, timeout: Duration, pin: Option<&[u8; 20]>) -> Result<ChildRun, ChildError> {
    let cstr = |s: &str| CString::new(s).map_err(|_| io::Error::other("NUL in argument"));
    let exe_c = cstr(exe)?;
    let mut argv_c = vec![exe_c.clone()];
    for a in args {
        argv_c.push(cstr(a)?);
    }
    let mut argv: Vec<*mut libc::c_char> = argv_c.iter().map(|c| c.as_ptr() as *mut _).collect();
    argv.push(std::ptr::null_mut());
    let mut p = [0; 2];
    if unsafe { libc::pipe(p.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let (rd, wr) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    // dup2 onto the same number keeps FD_CLOEXEC, and CLOEXEC_DEFAULT would then close it: pass a copy above 3.
    let pass = match pass_fd {
        Some(fd) => {
            let c = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 4) };
            if c < 0 {
                return Err(io::Error::last_os_error().into());
            }
            Some(unsafe { OwnedFd::from_raw_fd(c) })
        }
        None => None,
    };
    for fd in [&rd, &wr] {
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let mut pid: libc::pid_t = 0;
    let rc = unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        let mut acts: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        libc::posix_spawnattr_init(&mut attr);
        libc::posix_spawn_file_actions_init(&mut acts);
        let flags = libc::POSIX_SPAWN_CLOEXEC_DEFAULT | libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETSIGMASK | libc::POSIX_SPAWN_START_SUSPENDED;
        libc::posix_spawnattr_setflags(&mut attr, flags as libc::c_short);
        let mut all: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::posix_spawnattr_setsigdefault(&mut attr, &all);
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::posix_spawnattr_setsigmask(&mut attr, &none);
        libc::posix_spawn_file_actions_addopen(&mut acts, 0, c"/dev/null".as_ptr(), libc::O_RDONLY, 0);
        libc::posix_spawn_file_actions_adddup2(&mut acts, wr.as_raw_fd(), 1);
        libc::posix_spawn_file_actions_adddup2(&mut acts, wr.as_raw_fd(), 2);
        if let Some(fd) = &pass {
            libc::posix_spawn_file_actions_adddup2(&mut acts, fd.as_raw_fd(), 3);
        }
        let rc = libc::posix_spawn(&mut pid, exe_c.as_ptr(), &acts, &attr, argv.as_ptr(), environ);
        libc::posix_spawn_file_actions_destroy(&mut acts);
        libc::posix_spawnattr_destroy(&mut attr);
        rc
    };
    drop(wr);
    drop(pass);
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc).into());
    }
    if let Err(why) = admit(pid, pin) {
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let mut st = 0;
        while unsafe { libc::waitpid(pid, &mut st, 0) } < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {}
        return Err(ChildError::Image(why));
    }
    unsafe { libc::kill(pid, libc::SIGCONT) };
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    let mut eof = false;
    while !eof && out.len() < 64 * 1024 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut pfd = libc::pollfd { fd: rd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let n = unsafe { libc::poll(&mut pfd, 1, left.as_millis().clamp(1, i32::MAX as u128) as i32) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if n <= 0 {
            continue;
        }
        let got = unsafe { libc::read(rd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        match got {
            0 => eof = true,
            n if n > 0 => out.extend_from_slice(&buf[..n as usize]),
            _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            _ => eof = true,
        }
    }
    let status = loop {
        let mut st = 0;
        let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
        if r == pid {
            break Some(if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) });
        }
        if r < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break Some(-1);
        }
        if Instant::now() >= deadline {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            let mut st = 0;
            while unsafe { libc::waitpid(pid, &mut st, 0) } < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {}
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(ChildRun { output: String::from_utf8_lossy(&out).into_owned(), status })
}

/// The handoff target as validated. Probe, verify and exec can only name it by path, so each first checks that the
/// path still leads to this file; the held descriptor keeps its inode number from being reused meanwhile.
pub struct Target {
    path: CString,
    _held: OwnedFd,
    dev: libc::dev_t,
    ino: libc::ino_t,
}

impl Target {
    pub fn open(path: &str) -> io::Result<Self> {
        let path = CString::new(path).map_err(|_| io::Error::other("NUL in path"))?;
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let held = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(held.as_raw_fd(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if st.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(io::Error::other("not a regular file"));
        }
        Ok(Self { path, _held: held, dev: st.st_dev, ino: st.st_ino })
    }

    pub fn unchanged(&self) -> bool {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::stat(self.path.as_ptr(), &mut st) };
        rc == 0 && st.st_dev == self.dev && st.st_ino == self.ino
    }
}

pub fn parse_probe(output: &str) -> Option<(u16, u16)> {
    let line = output.lines().next()?.strip_prefix(PROBE_PREFIX)?;
    let mut it = line.split_whitespace();
    let (lo, hi) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    (it.next().is_none() && lo <= hi && lo >= 1).then_some((lo, hi))
}

/// Frozen output: an older image parses it from a newer binary.
pub fn probe_line() -> String {
    format!("{PROBE_PREFIX} {SCHEMA_MIN} {SCHEMA_MAX}")
}

pub fn parse_verify(output: &str) -> Option<(u16, usize, Option<[u8; 20]>)> {
    let line = output.lines().find(|l| l.starts_with(VERIFY_PREFIX))?;
    let (mut schema, mut sessions, mut cdhash) = (None, None, None);
    for kv in line[VERIFY_PREFIX.len()..].split_whitespace() {
        match kv.split_once('=')? {
            ("schema", v) => schema = v.parse().ok(),
            ("sessions", v) => sessions = v.parse().ok(),
            ("cdhash", "none") => cdhash = Some(None),
            ("cdhash", v) => cdhash = Some(Some(muya_proto::unhex(v)?.try_into().ok()?)),
            _ => {}
        }
    }
    Some((schema?, sessions?, cdhash?))
}

/// The verifier reports its own cdhash so the writer can prove probe, verify and exec met the same file (D15).
pub fn verify_line(blob: &Blob, own: Option<[u8; 20]>) -> String {
    let cd = own.map_or("none".to_owned(), |h| muya_proto::hex(&h));
    format!("{VERIFY_PREFIX} schema={} sessions={} cdhash={cd}", blob.schema, blob.sessions.len())
}

/// D20: default-deny inheritance, so a descriptor some path forgot to mark close-on-exec still dies at the exec.
/// FD_CLOEXEC is cleared only because the inherit action rejects it; returns the errno, only on failure.
pub fn exec_in_place(exe: &CStr, argv: &[CString], inherit: &[RawFd]) -> i32 {
    let mut argv_p: Vec<*mut libc::c_char> = argv.iter().map(|c| c.as_ptr() as *mut _).collect();
    argv_p.push(std::ptr::null_mut());
    let mut rc = 0;
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut old);
        let flags: Vec<(RawFd, libc::c_int)> = inherit.iter().map(|&fd| (fd, libc::fcntl(fd, libc::F_GETFD))).collect();
        for &fd in inherit {
            libc::fcntl(fd, libc::F_SETFD, 0);
        }
        for attempt in 0..EXEC_TRIES {
            if attempt > 0 {
                std::thread::sleep(EXEC_RETRY_GAP);
            }
            let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
            let mut fa: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
            libc::posix_spawnattr_init(&mut attr);
            libc::posix_spawn_file_actions_init(&mut fa);
            libc::posix_spawnattr_setflags(&mut attr, (libc::POSIX_SPAWN_SETEXEC | libc::POSIX_SPAWN_CLOEXEC_DEFAULT) as libc::c_short);
            rc = 0;
            for &fd in inherit {
                let r = posix_spawn_file_actions_addinherit_np(&mut fa, fd);
                if r != 0 {
                    rc = r;
                }
            }
            if rc == 0 {
                rc = libc::posix_spawn(std::ptr::null_mut(), exe.as_ptr(), &fa, &attr, argv_p.as_ptr(), environ);
            }
            libc::posix_spawn_file_actions_destroy(&mut fa);
            libc::posix_spawnattr_destroy(&mut attr);
        }
        for (fd, f) in flags {
            if f >= 0 {
                libc::fcntl(fd, libc::F_SETFD, f);
            }
        }
        libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
    }
    rc
}

/// The old image blocked every signal around the exec call, and the mask survives into the new image.
pub fn unblock_signals() {
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
    }
}

/// AS1: a handler running while the image is replaced killed exec'd images in golang/go#41702; synchronous fault
/// handlers (Rust's stack-overflow guard) cannot be triggered from outside, so only asynchronous ones count.
pub fn async_signal_handlers() -> Vec<i32> {
    const SYNC: [i32; 6] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGTRAP, libc::SIGSYS];
    (1..32)
        .filter(|s| !SYNC.contains(s) && *s != libc::SIGKILL && *s != libc::SIGSTOP)
        .filter(|&s| {
            let mut a: libc::sigaction = unsafe { std::mem::zeroed() };
            let rc = unsafe { libc::sigaction(s, std::ptr::null(), &mut a) };
            rc == 0 && a.sa_sigaction != libc::SIG_DFL && a.sa_sigaction != libc::SIG_IGN
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample() -> Blob {
        let mut tracker = ModeTracker::default();
        tracker.feed(b"\x1b[?2004h\x1b[?1049h\x1b[>1u");
        Blob {
            schema: 1,
            writer_pid: 4242,
            cdhash: Some([7; 20]),
            listener_fd: 3,
            socket_path: "/tmp/ptyd.sock".into(),
            next_id: 9,
            build: "0.1.0+5.0.13".into(),
            sessions: vec![
                BlobSession {
                    id: 2,
                    pid: 501,
                    master_fd: 7,
                    cols: 120,
                    rows: 40,
                    exited: None,
                    uuid: Some(muya_proto::uuid_v4_from([1; 16])),
                    cwd: "/w/ş".into(),
                    ring_start: 1000,
                    ring: b"hello\x1b[31m".to_vec(),
                    tracker,
                },
                BlobSession {
                    id: 5,
                    pid: 502,
                    master_fd: 8,
                    cols: 80,
                    rows: 24,
                    exited: Some(3),
                    uuid: None,
                    cwd: String::new(),
                    ring_start: 0,
                    ring: Vec::new(),
                    tracker: ModeTracker::default(),
                },
            ],
        }
    }

    /// M4: `ShmBlob::create` fails when the name cannot be removed or the descriptor cannot be kept from children.
    #[test]
    fn shm_unlink_and_cloexec_failures_are_errors() {
        let gone = CString::new("/muya-ho-never-created-name").unwrap();
        assert!(unlink_shm(&gone).is_err());
        assert!(set_cloexec(-1).is_err());
        let p = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
        assert!(set_cloexec(p).is_ok());
        unsafe { libc::close(p) };
    }

    #[test]
    fn schema_choice_is_the_highest_common_one() {
        assert_eq!(choose_schema((1, 2), (1, 1)), Some(1));
        assert_eq!(choose_schema((1, 2), (1, 3)), Some(2));
        assert_eq!(choose_schema((2, 3), (1, 1)), None);
        assert_eq!(choose_schema((1, 1), (1, 1)), Some(1));
    }

    #[test]
    fn probe_and_verify_lines_parse() {
        assert_eq!(parse_probe(&probe_line()), Some((SCHEMA_MIN, SCHEMA_MAX)));
        assert_eq!(parse_probe("muya-handoff schemas 1 3\nextra"), Some((1, 3)));
        for bad in ["", "muya-handoff schemas 3 1", "muya-handoff schemas 0 1", "muya-handoff schemas 1", "x 1 1", "muya-handoff schemas 1 1 1"] {
            assert_eq!(parse_probe(bad), None, "{bad:?}");
        }
        let b = sample();
        assert_eq!(parse_verify(&verify_line(&b, Some([0xab; 20]))), Some((1, 2, Some([0xab; 20]))));
        assert_eq!(parse_verify(&verify_line(&b, None)), Some((1, 2, None)));
        assert_eq!(parse_verify("muya-handoff verified schema=1 sessions=2"), None);
    }

    #[test]
    fn decode_rejects_every_truncation_and_bit_flip_in_the_header() {
        let bytes = encode(&sample(), 1);
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut], cut).is_err(), "cut {cut}");
        }
        for i in 0..HEADER_LEN {
            let mut b = bytes.clone();
            b[i] ^= 0x10;
            // Flags and reserved words are not interpreted by schema 1.
            if (10..12).contains(&i) || (32..40).contains(&i) {
                continue;
            }
            assert!(decode(&b, b.len()).is_err(), "flip at {i}");
        }
    }
}
