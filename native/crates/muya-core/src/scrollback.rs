//! Encrypted, bounded scrollback at rest for the crash and reboot paths (P2.4, D8, D24); the record layout is D24's
//! 32-byte header plus a 12-byte frame (length, seq) the reader needs before it can decrypt.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use rand::RngCore;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub const MAGIC: [u8; 4] = *b"MUSB";
pub const SCHEMA: u16 = 1;
pub const HEADER_LEN: usize = 32;
/// Length + sequence number after the header: the reader needs both before it can decrypt.
pub const FRAME_LEN: usize = 12;
pub const TAG_LEN: usize = 16;
pub const FLAG_BASE: u16 = 1;
pub const SCROLLBACK_PERSIST_BYTES: usize = 1 << 20;
pub const SEGMENT_MAX: usize = 64 << 10;
/// Compaction starts before the segments after the base would exceed this (D24).
pub const SEGMENTS_LIMIT: usize = 1 << 20;
/// A pending segment is written after this much quiet...
pub const FLUSH_IDLE: Duration = Duration::from_secs(2);
/// ...and at least this often while the session prints (AS7).
pub const FLUSH_MAX_AGE: Duration = Duration::from_secs(5);
/// Half the 2^32 random-nonce invocations NIST SP 800-38D allows per key (D24).
pub const ROTATE_AT: u64 = 1 << 31;
/// The write counter is persisted ahead in steps of this (D24).
pub const COUNTER_STEP: u64 = 1024;
pub const KEY_WAIT: Duration = Duration::from_secs(5);
pub const KEY_LEN: usize = 32;
pub const DIR_NAME: &str = "scrollback";
pub const COUNTER_FILE: &str = "scrollback-key.json";
/// The dev-build key (no Team ID): a `0600` file in the state dir, never the Keychain (AC43).
pub const KEY_FILE: &str = "scrollback.key";
/// `flock`ed around opening and rotating the key, so two muyads on one state dir never mint two keys.
pub const KEY_LOCK_FILE: &str = "scrollback-key.lock";
#[cfg(not(feature = "e2e"))]
pub const KEYCHAIN_SERVICE: &str = "com.staunch.muya.scrollback";
#[cfg(feature = "e2e")]
pub const KEYCHAIN_SERVICE: &str = "com.staunch.muya.e2e.scrollback";
pub const KEYCHAIN_ACCOUNT: &str = "scrollback-key";
/// D24 reset after replay. `ESC 7` first: on the primary screen `?1049l` restores a stale saved cursor and the restored
/// line overwrote the last stored rows; on the alternate screen it saves only that screen's cursor.
pub const MODE_RESET: &[u8] = b"\x1b7\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[0m\x1b[?25h\x1b[=0;1u";
pub const RESTORED_LINE: &[u8] = "\r\n\u{2014} restored \u{2014}\r\n".as_bytes();

/// Session UUIDs are the only thing that names a file here: 36 characters, lowercase hex and hyphens.
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Bounds what [`read_and_repair`] loads: a base record plus a full segment budget written one byte per record.
pub const RECORD_OVERHEAD: usize = HEADER_LEN + FRAME_LEN + TAG_LEN;
pub const MAX_FILE_BYTES: u64 = (SCROLLBACK_PERSIST_BYTES + RECORD_OVERHEAD + SEGMENTS_LIMIT * (1 + RECORD_OVERHEAD)) as u64;

fn temp_prefix(path: &Path) -> Option<String> {
    Some(format!(".{}.tmp-", path.file_name()?.to_str()?))
}

/// A new `0600` temp file beside `path`: never an existing file and never through a symlink, so a planted name cannot
/// redirect the write; the pid in the name lets [`sweep_temps`] tell a crashed writer's leftovers from a live one's.
pub fn create_private_temp(path: &Path) -> io::Result<(PathBuf, File)> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let prefix = temp_prefix(path).ok_or_else(|| invalid("no file name"))?;
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{prefix}{}-{n}-{:08x}", std::process::id(), rand::random::<u32>()));
    let f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok((tmp, f))
}

/// Removes temp files of `path` left by a process that no longer runs.
pub fn sweep_temps(path: &Path) {
    let (Some(dir), Some(prefix)) = (path.parent(), temp_prefix(path)) else { return };
    sweep(dir, |n| n.starts_with(&prefix));
}

/// [`sweep_temps`] for every file in `dir` (the `scrollback/` files, one temp name per session).
pub fn sweep_dir_temps(dir: &Path) {
    sweep(dir, |n| n.starts_with('.'));
}

fn sweep(dir: &Path, mine: impl Fn(&str) -> bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(n) = name.to_str().filter(|n| mine(n)) else { continue };
        let Some(pid) = n.rsplit_once(".tmp-").and_then(|(_, r)| r.split('-').next()?.parse::<i32>().ok()) else { continue };
        let gone = pid != std::process::id() as i32 && unsafe { libc::kill(pid, 0) } == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if gone {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (tmp, mut f) = create_private_temp(path)?;
    let res = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// An exclusive `flock` on `path`, held until dropped. Serializes a muyad and its successor on shared state files.
pub struct FileLock(#[allow(dead_code)] File);

pub fn lock_file(path: &Path) -> io::Result<FileLock> {
    use std::os::fd::AsRawFd;
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    loop {
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(FileLock(f));
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// [`lock_file`] without waiting: `Ok(None)` while another holder has it.
pub fn try_lock_file(path: &Path) -> io::Result<Option<FileLock>> {
    use std::os::fd::AsRawFd;
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    loop {
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(FileLock(f)));
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EWOULDBLOCK) => return Ok(None),
            _ => return Err(e),
        }
    }
}

/// Refuses a file this user does not solely own: a symlink, another owner, or any group/other permission bit.
pub fn check_private(f: &File, what: &str) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let m = f.metadata()?;
    let euid = unsafe { libc::geteuid() };
    if !m.is_file() || m.uid() != euid || m.mode() & 0o077 != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{what} is not a private file of this user (uid {}, mode {:o})", m.uid(), m.mode() & 0o777)));
    }
    Ok(())
}

// ---- keys ----------------------------------------------------------------------------------------------------------

/// The current key and at most one predecessor, so records written just before a rotation stay readable.
pub struct KeyRing {
    keys: Vec<(u64, Zeroizing<[u8; KEY_LEN]>)>,
}

impl std::fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KeyRing(ids {:?})", self.keys.iter().map(|k| k.0).collect::<Vec<_>>())
    }
}

impl KeyRing {
    pub fn generate(id: u64) -> Self {
        let mut k = Zeroizing::new([0u8; KEY_LEN]);
        rand::rng().fill_bytes(k.as_mut());
        Self { keys: vec![(id, k)] }
    }

    pub fn current_id(&self) -> u64 {
        self.keys.last().map_or(0, |k| k.0)
    }

    fn current(&self) -> &[u8; KEY_LEN] {
        &self.keys.last().expect("a ring always holds a key").1
    }

    fn get(&self, id: u64) -> Option<&[u8; KEY_LEN]> {
        self.keys.iter().find(|k| k.0 == id).map(|k| &*k.1)
    }

    /// HMAC-SHA256 of `msg` under a key derived from the current ring key; returns that key's id with the tag.
    pub fn facts_mac(&self, msg: &[u8]) -> (u64, [u8; 32]) {
        use hkdf::hmac::Mac;
        let mut out = [0u8; 32];
        out.copy_from_slice(&facts_hmac(self.current(), msg).finalize().into_bytes());
        (self.current_id(), out)
    }

    /// Constant-time check of a [`KeyRing::facts_mac`] tag; any key still in the ring verifies.
    pub fn facts_verify(&self, id: u64, msg: &[u8], tag: &[u8]) -> bool {
        use hkdf::hmac::Mac;
        self.get(id).is_some_and(|k| facts_hmac(k, msg).verify_slice(tag).is_ok())
    }

    fn rotated(&self) -> Self {
        let mut next = Self::generate(self.current_id() + 1);
        let last = self.keys.last().map(|(id, k)| (*id, Zeroizing::new(**k)));
        next.keys.splice(0..0, last);
        next
    }

    /// `schema u16 | count u16 | (id u64 | key 32)*`; the Keychain item and the dev key file hold these bytes.
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(4 + self.keys.len() * 40));
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&(self.keys.len() as u16).to_le_bytes());
        for (id, k) in &self.keys {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&k[..]);
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> io::Result<Self> {
        if b.len() < 4 || u16::from_le_bytes([b[0], b[1]]) != 1 {
            return Err(invalid("unknown scrollback key format"));
        }
        let n = u16::from_le_bytes([b[2], b[3]]) as usize;
        if n == 0 || b.len() != 4 + n * 40 {
            return Err(invalid("scrollback key has the wrong length"));
        }
        let keys = b[4..]
            .chunks_exact(40)
            .map(|c| {
                let mut k = Zeroizing::new([0u8; KEY_LEN]);
                k.copy_from_slice(&c[8..]);
                (u64::from_le_bytes(c[..8].try_into().unwrap()), k)
            })
            .collect();
        Ok(Self { keys })
    }
}

type HmacSha256 = hkdf::hmac::Hmac<sha2::Sha256>;
/// Domain separation: the ring key also encrypts scrollback, so the MAC uses a subkey derived from it.
const FACTS_LABEL: &[u8] = b"muya registry resume facts v1";

fn facts_hmac(key: &[u8; KEY_LEN], msg: &[u8]) -> HmacSha256 {
    use hkdf::hmac::{KeyInit, Mac};
    let mut d = <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    d.update(FACTS_LABEL);
    let mut sub = Zeroizing::new([0u8; 32]);
    sub.copy_from_slice(&d.finalize().into_bytes());
    let mut m = <HmacSha256 as KeyInit>::new_from_slice(&sub[..]).expect("HMAC takes any key length");
    m.update(msg);
    m
}

pub trait KeyStore: Send {
    fn load(&self) -> io::Result<Option<KeyRing>>;
    fn store(&self, ring: &KeyRing) -> io::Result<()>;
}

/// Dev / test builds only (no Team ID): a `0600` file in the state dir (D8, AC43).
pub struct FileKeyStore {
    pub path: PathBuf,
}

impl KeyStore for FileKeyStore {
    /// A key file someone else could have read or planted is refused, never used and never silently replaced.
    fn load(&self) -> io::Result<Option<KeyRing>> {
        let mut f = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(io::Error::new(io::ErrorKind::PermissionDenied, "the scrollback key file is a symlink")),
            Err(e) => return Err(e),
        };
        check_private(&f, "the scrollback key file")?;
        let mut b = Zeroizing::new(Vec::new());
        f.read_to_end(&mut b)?;
        KeyRing::from_bytes(&b).map(Some)
    }

    fn store(&self, ring: &KeyRing) -> io::Result<()> {
        sweep_temps(&self.path);
        atomic_write_private(&self.path, &ring.to_bytes())
    }
}

/// Signed builds: a generic-password item in the file-based login keychain (§7; no data-protection keychain).
pub struct KeychainKeyStore {
    pub service: String,
}

#[cfg(not(feature = "e2e"))]
impl KeyStore for KeychainKeyStore {
    fn load(&self) -> io::Result<Option<KeyRing>> {
        match security_framework::passwords::get_generic_password(&self.service, KEYCHAIN_ACCOUNT) {
            Ok(b) => KeyRing::from_bytes(&Zeroizing::new(b)).map(Some),
            // errSecItemNotFound
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(io::Error::other(format!("Keychain read failed: {e}"))),
        }
    }

    fn store(&self, ring: &KeyRing) -> io::Result<()> {
        security_framework::passwords::set_generic_password(&self.service, KEYCHAIN_ACCOUNT, &ring.to_bytes())
            .map_err(|e| io::Error::other(format!("Keychain write failed: {e}")))
    }
}

/// The keychain file of an e2e build: an absolute path its LaunchAgent sets (bundle.sh `MUYA_E2E_KEYCHAIN`).
#[cfg(feature = "e2e")]
pub const E2E_KEYCHAIN_ENV: &str = "MUYA_E2E_KEYCHAIN";

// D17: HOME is redirected, so the default search list is the wrong one; without a named file there is no key.
// Interaction stays off: a prompt would land on the operator's screen, and AC50 requires that none appears.
#[cfg(feature = "e2e")]
impl KeychainKeyStore {
    fn keychain() -> io::Result<security_framework::os::macos::keychain::SecKeychain> {
        let path = std::env::var(E2E_KEYCHAIN_ENV)
            .ok()
            .filter(|p| p.starts_with('/'))
            .ok_or_else(|| io::Error::other(format!("e2e build: {E2E_KEYCHAIN_ENV} is not an absolute path, no scrollback key")))?;
        security_framework::os::macos::keychain::SecKeychain::open(&path).map_err(|e| io::Error::other(format!("Keychain open failed: {e}")))
    }
}

#[cfg(feature = "e2e")]
impl KeyStore for KeychainKeyStore {
    fn load(&self) -> io::Result<Option<KeyRing>> {
        let kc = Self::keychain()?;
        let _quiet = security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
            .map_err(|e| io::Error::other(format!("Keychain: {e}")))?;
        match kc.find_generic_password(&self.service, KEYCHAIN_ACCOUNT) {
            Ok((pw, _)) => KeyRing::from_bytes(&Zeroizing::new(pw.as_ref().to_vec())).map(Some),
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(io::Error::other(format!("Keychain read failed: {e}"))),
        }
    }

    fn store(&self, ring: &KeyRing) -> io::Result<()> {
        let kc = Self::keychain()?;
        let _quiet = security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
            .map_err(|e| io::Error::other(format!("Keychain: {e}")))?;
        kc.set_generic_password(&self.service, KEYCHAIN_ACCOUNT, &ring.to_bytes())
            .map_err(|e| io::Error::other(format!("Keychain write failed: {e}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    Keychain { service: String },
    File { path: PathBuf },
    None,
}

/// Pure selection (AC43): a Team ID means the login Keychain; an ad-hoc or unsigned (dev) build means the state-dir
/// file; a certificate-signed build whose Team ID could not be read gets no key, never a file (§7); the hook, none.
pub fn select_key_source(team: Option<&str>, dev_signed: bool, no_key_hook: bool, state_dir: &Path, service: &str) -> KeySource {
    if no_key_hook {
        return KeySource::None;
    }
    match team {
        Some(t) if !t.is_empty() => KeySource::Keychain { service: service.to_owned() },
        _ if dev_signed => KeySource::File { path: state_dir.join(KEY_FILE) },
        _ => KeySource::None,
    }
}

impl KeySource {
    pub fn store(&self) -> Option<Box<dyn KeyStore>> {
        match self {
            KeySource::Keychain { service } => Some(Box::new(KeychainKeyStore { service: service.clone() })),
            KeySource::File { path } => Some(Box::new(FileKeyStore { path: path.clone() })),
            KeySource::None => None,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Counter {
    schema: u16,
    key_id: u64,
    writes: u64,
}

/// The key ring plus its write counter. The counter on disk is a ceiling: a restart resumes from it, never below.
pub struct KeyManager {
    store: Box<dyn KeyStore>,
    ring: KeyRing,
    counter_path: PathBuf,
    writes: u64,
    ceiling: u64,
    rotate_at: u64,
    step: u64,
    epoch: u64,
}

impl KeyManager {
    pub fn open(store: Box<dyn KeyStore>, counter_path: &Path) -> io::Result<Self> {
        Self::open_inner(store, counter_path, ROTATE_AT, COUNTER_STEP)
    }

    /// `rotate_at` / `step` are injectable so tests reach a rotation without 2^31 writes.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn open_with(store: Box<dyn KeyStore>, counter_path: &Path, rotate_at: u64, step: u64) -> io::Result<Self> {
        Self::open_inner(store, counter_path, rotate_at, step)
    }

    fn lock_path(counter_path: &Path) -> PathBuf {
        counter_path.with_file_name(KEY_LOCK_FILE)
    }

    fn open_inner(store: Box<dyn KeyStore>, counter_path: &Path, rotate_at: u64, step: u64) -> io::Result<Self> {
        let _lock = lock_file(&Self::lock_path(counter_path))?;
        sweep_temps(counter_path);
        let loaded = store.load()?;
        let raw = std::fs::read(counter_path).ok();
        let schema = raw.as_deref().and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok()).and_then(|v| v.get("schema")?.as_u64());
        if schema.is_some_and(|s| s > 1) {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "scrollback-key.json is from a newer build"));
        }
        let counter: Option<Counter> = raw.and_then(|b| serde_json::from_slice(&b).ok());
        let (ring, writes, fresh) = match (loaded, counter) {
            (Some(ring), Some(c)) if c.schema == 1 && c.key_id == ring.current_id() => (ring, c.writes, false),
            // A key without its counter: how often it was used is unknown, so it is retired.
            (Some(ring), _) => (ring.rotated(), 0, true),
            (None, _) => (KeyRing::generate(1), 0, true),
        };
        if fresh {
            store.store(&ring)?;
        }
        let km = Self { store, ring, counter_path: counter_path.to_owned(), writes, ceiling: writes, rotate_at, step, epoch: 0 };
        km.persist_counter(writes)?;
        Ok(km)
    }

    fn persist_counter(&self, writes: u64) -> io::Result<()> {
        let c = Counter { schema: 1, key_id: self.ring.current_id(), writes };
        atomic_write_private(&self.counter_path, &serde_json::to_vec(&c).map_err(io::Error::other)?)
    }

    pub fn writes(&self) -> u64 {
        self.writes
    }

    pub fn key_id(&self) -> u64 {
        self.ring.current_id()
    }

    /// Bumped by every rotation: writers re-base so no file outlives the key that wrote its base.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn ring(&self) -> &KeyRing {
        &self.ring
    }

    fn rotate(&mut self) -> io::Result<()> {
        let _lock = lock_file(&Self::lock_path(&self.counter_path))?;
        // Another muyad on this state dir may have rotated first: build on its ring, never mint a second key under one id.
        let base = match self.store.load()? {
            Some(r) if r.current_id() > self.ring.current_id() => r,
            _ => KeyRing { keys: self.ring.keys.iter().map(|(id, k)| (*id, Zeroizing::new(**k))).collect() },
        };
        let next = base.rotated();
        self.store.store(&next)?;
        self.ring = next;
        self.writes = 0;
        self.ceiling = 0;
        self.epoch += 1;
        self.persist_counter(0)
    }

    /// Accounts for one encryption and returns the key to use; the counter ceiling is on disk before the write.
    fn take(&mut self) -> io::Result<(u64, [u8; KEY_LEN])> {
        if self.writes >= self.rotate_at {
            self.rotate()?;
        }
        if self.writes >= self.ceiling {
            let next = self.ceiling + self.step;
            self.persist_counter(next)?;
            self.ceiling = next;
        }
        self.writes += 1;
        Ok((self.ring.current_id(), *self.ring.current()))
    }
}

// ---- records -------------------------------------------------------------------------------------------------------

fn aad(uuid: &str, index: u64, head: &[u8]) -> Vec<u8> {
    let mut a = Vec::with_capacity(uuid.len() + 8 + head.len());
    a.extend_from_slice(uuid.as_bytes());
    a.extend_from_slice(&index.to_le_bytes());
    a.extend_from_slice(head);
    a
}

pub fn seal_record(km: &mut KeyManager, uuid: &str, index: u64, seq: u64, flags: u16, plain: &[u8]) -> io::Result<Vec<u8>> {
    let (key_id, key) = km.take()?;
    let key = Zeroizing::new(key);
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    let ct_len = (plain.len() + TAG_LEN) as u32;
    let mut out = Vec::with_capacity(HEADER_LEN + FRAME_LEN + ct_len as usize);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&SCHEMA.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&key_id.to_le_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&ct_len.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key[..]));
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad: &aad(uuid, index, &out) })
        .map_err(|_| io::Error::other("scrollback encryption failed"))?;
    out.extend_from_slice(&ct);
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub flags: u16,
    pub key_id: u64,
    pub seq: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub records: Vec<Record>,
    pub good_len: usize,
    pub bad_tail: bool,
    /// A newer build wrote it: never cut or replaced by this one (§7 higher-schema rule).
    pub newer: bool,
}

fn first_schema(bytes: &[u8]) -> Option<u16> {
    (bytes.len() >= 6 && bytes[..4] == MAGIC).then(|| u16::from_le_bytes([bytes[4], bytes[5]]))
}

/// Reads records up to the first that is incomplete or fails authentication. Record 0 must be a base.
pub fn parse_records(bytes: &[u8], uuid: &str, ring: &KeyRing) -> Parsed {
    let mut p = Parsed::default();
    let mut at = 0usize;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if rest.len() < HEADER_LEN + FRAME_LEN || rest[..4] != MAGIC {
            p.bad_tail = true;
            break;
        }
        let schema = u16::from_le_bytes([rest[4], rest[5]]);
        let flags = u16::from_le_bytes([rest[6], rest[7]]);
        let key_id = u64::from_le_bytes(rest[8..16].try_into().unwrap());
        let ct_len = u32::from_le_bytes(rest[32..36].try_into().unwrap()) as usize;
        let seq = u64::from_le_bytes(rest[36..44].try_into().unwrap());
        let index = p.records.len() as u64;
        let is_base = flags & FLAG_BASE != 0;
        let end = HEADER_LEN + FRAME_LEN + ct_len;
        if schema > SCHEMA {
            p.newer = true;
            break;
        }
        let expected = p.records.last().map(|r| if r.flags & FLAG_BASE != 0 { r.seq } else { r.seq + r.data.len() as u64 });
        if schema != SCHEMA || ct_len < TAG_LEN || rest.len() < end || is_base != (index == 0) || expected.is_some_and(|e| e != seq) {
            p.bad_tail = true;
            break;
        }
        let Some(key) = ring.get(key_id) else {
            p.bad_tail = true;
            break;
        };
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key[..]));
        let head = &rest[..HEADER_LEN + FRAME_LEN];
        let nonce = Nonce::from_slice(&rest[16..28]);
        match cipher.decrypt(nonce, Payload { msg: &rest[HEADER_LEN + FRAME_LEN..end], aad: &aad(uuid, index, head) }) {
            Ok(data) => p.records.push(Record { flags, key_id, seq, data }),
            Err(_) => {
                p.bad_tail = true;
                break;
            }
        }
        at += end;
        p.good_len = at;
    }
    p
}

#[derive(Debug, Clone)]
pub struct Replay {
    pub base_seq: u64,
    pub end_seq: u64,
    pub base: Vec<u8>,
    pub segments: Vec<(u64, Vec<u8>)>,
}

impl Replay {
    /// Base, segments, then the mode reset and the `— restored —` line (D24). Feed it under the reply gate.
    pub fn stream(&self) -> Vec<u8> {
        let mut out = self.base.clone();
        for (_, s) in &self.segments {
            out.extend_from_slice(s);
        }
        out.extend_from_slice(MODE_RESET);
        out.extend_from_slice(RESTORED_LINE);
        out
    }
}

/// Reads `path`, cuts a damaged tail off on disk, and returns what is replayable. A file without a readable base is
/// removed (its key is gone or it was never complete) and `None` returned.
pub fn read_and_repair(path: &Path, uuid: &str, ring: &KeyRing) -> io::Result<Option<Replay>> {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    // Checked before parsing: a cut prefix would read as a damaged tail and the repair would truncate the file.
    if f.metadata()?.len() > MAX_FILE_BYTES {
        return Err(invalid("scrollback file is larger than any this build writes; left untouched"));
    }
    let mut bytes = Vec::new();
    Read::take(&mut f, MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid("scrollback file grew past the bound while being read; left untouched"));
    }
    let p = parse_records(&bytes, uuid, ring);
    if p.newer {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "written by a newer build; left untouched"));
    }
    if p.records.is_empty() {
        std::fs::remove_file(path)?;
        return Ok(None);
    }
    if p.bad_tail {
        let f = OpenOptions::new().write(true).open(path)?;
        f.set_len(p.good_len as u64)?;
        f.sync_all()?;
    }
    let mut it = p.records.into_iter();
    let base = it.next().expect("non-empty");
    let mut end_seq = base.seq;
    let segments: Vec<(u64, Vec<u8>)> = it
        .map(|r| {
            end_seq = r.seq + r.data.len() as u64;
            (r.seq, r.data)
        })
        .collect();
    Ok(Some(Replay { base_seq: base.seq, end_seq, base: base.data, segments }))
}

/// The newest rows of a VT snapshot that fit in `max` bytes, cut at a row boundary, after a terminal reset. The
/// earlier rows' modes and styles are dropped with them; replay ends with a mode reset anyway.
pub fn bound_base(stream: &[u8], max: usize) -> Vec<u8> {
    if stream.len() <= max {
        return stream.to_vec();
    }
    const RESET: &[u8] = b"\x1bc";
    let room = max.saturating_sub(RESET.len());
    let from = stream.len() - room;
    let start = match stream[from - 1] {
        b'\n' => Some(from),
        _ => stream[from..].iter().position(|&b| b == b'\n').map(|i| from + i + 1),
    };
    let mut out = RESET.to_vec();
    if let Some(s) = start {
        out.extend_from_slice(&stream[s..]);
    }
    out
}

// ---- files ---------------------------------------------------------------------------------------------------------

/// The `scrollback/` directory, `0700` (also when it existed with wider modes).
pub fn ensure_dir(state_dir: &Path) -> io::Result<PathBuf> {
    let dir = state_dir.join(DIR_NAME);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    sweep_dir_temps(&dir);
    Ok(dir)
}

pub fn file_path(dir: &Path, uuid: &str) -> io::Result<PathBuf> {
    if !is_uuid(uuid) {
        return Err(invalid("not a session uuid"));
    }
    Ok(dir.join(format!("{uuid}.bin")))
}

pub fn remove(dir: &Path, uuid: &str) -> io::Result<()> {
    match std::fs::remove_file(file_path(dir, uuid)?) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// One session's file. Any write error removes the file and leaves the writer `unavailable` for good (D24 `ENOSPC`).
pub struct FileWriter {
    path: PathBuf,
    uuid: String,
    file: Option<File>,
    index: u64,
    seg_total: usize,
    unavailable: bool,
    tmp: Option<PathBuf>,
    /// Test seam: the next write fails with this errno before touching the disk.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fail_next: Option<i32>,
}

impl FileWriter {
    pub fn new(dir: &Path, uuid: &str) -> io::Result<Self> {
        Ok(Self {
            path: file_path(dir, uuid)?,
            uuid: uuid.to_owned(),
            file: None,
            index: 0,
            seg_total: 0,
            unavailable: false,
            tmp: None,
            #[cfg(any(test, feature = "test-hooks"))]
            fail_next: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn unavailable(&self) -> bool {
        self.unavailable
    }

    pub fn segment_bytes(&self) -> usize {
        self.seg_total
    }

    fn injected(&mut self) -> io::Result<()> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(errno) = self.fail_next.take() {
            return Err(io::Error::from_raw_os_error(errno));
        }
        Ok(())
    }

    fn drop_tmp(&mut self) {
        if let Some(t) = self.tmp.take() {
            let _ = std::fs::remove_file(t);
        }
    }

    fn fail(&mut self, e: io::Error) -> io::Error {
        self.unavailable = true;
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
        self.drop_tmp();
        e
    }

    /// Temp + rename, so the old file stays complete until the new one is.
    pub fn write_base(&mut self, km: &mut KeyManager, seq: u64, snapshot: &[u8]) -> io::Result<()> {
        if self.unavailable {
            return Ok(());
        }
        if self.file.is_none() {
            let mut head = [0u8; 6];
            let n = File::open(&self.path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
            if first_schema(&head[..n]).is_some_and(|s| s > SCHEMA) {
                self.unavailable = true;
                return Err(io::Error::new(io::ErrorKind::Unsupported, "a newer build's file is left untouched"));
            }
        }
        let base = bound_base(snapshot, SCROLLBACK_PERSIST_BYTES);
        let res = (|| {
            self.injected()?;
            let rec = seal_record(km, &self.uuid, 0, seq, FLAG_BASE, &base)?;
            let (tmp, mut f) = create_private_temp(&self.path)?;
            self.tmp = Some(tmp.clone());
            f.write_all(&rec)?;
            f.sync_all()?;
            std::fs::rename(&tmp, &self.path)?;
            self.tmp = None;
            OpenOptions::new().append(true).open(&self.path)
        })();
        match res {
            Ok(f) => {
                self.file = Some(f);
                self.index = 1;
                self.seg_total = 0;
                Ok(())
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    pub fn append(&mut self, km: &mut KeyManager, seq: u64, data: &[u8]) -> io::Result<()> {
        if self.unavailable || data.is_empty() {
            return Ok(());
        }
        if self.file.is_none() {
            return Err(invalid("no base written yet"));
        }
        let res = (|| {
            self.injected()?;
            let rec = seal_record(km, &self.uuid, self.index, seq, 0, &data[..data.len().min(SEGMENT_MAX)])?;
            let f = self.file.as_mut().expect("checked");
            f.write_all(&rec)?;
            f.sync_data()
        })();
        match res {
            Ok(()) => {
                self.index += 1;
                self.seg_total += data.len().min(SEGMENT_MAX);
                Ok(())
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    pub fn discard(mut self) -> io::Result<()> {
        self.file = None;
        self.drop_tmp();
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut v = Vec::new();
    File::open(path)?.read_to_end(&mut v)?;
    Ok(v)
}

// ---- flush policy (runs on the session's own thread; no I/O) -------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flush {
    Segment { seq: u64, data: Vec<u8> },
    /// Write a new base from the terminal as it is now (it already holds every byte pushed so far).
    Base,
}

/// Decides when output becomes a segment and when a new base is due, so the file stays bounded (D24, AC23).
#[derive(Debug, Default)]
pub struct FlushPolicy {
    pending: Vec<u8>,
    pending_seq: u64,
    first_at: Option<Instant>,
    last_at: Option<Instant>,
    seg_total: usize,
    next_seq: Option<u64>,
}

impl FlushPolicy {
    pub fn push(&mut self, seq: u64, data: &[u8], now: Instant) -> Vec<Flush> {
        let mut out = Vec::new();
        if data.is_empty() {
            return out;
        }
        // Segments must continue each other (the reader stops at a gap), so lost output means a new base.
        if self.next_seq.is_some_and(|n| n != seq) {
            self.based();
            out.push(Flush::Base);
            return out;
        }
        self.next_seq = Some(seq + data.len() as u64);
        if self.pending.is_empty() {
            self.pending_seq = seq;
            self.first_at = Some(now);
        }
        self.pending.extend_from_slice(data);
        self.last_at = Some(now);
        while self.pending.len() >= SEGMENT_MAX {
            let rest = self.pending.split_off(SEGMENT_MAX);
            let chunk = std::mem::replace(&mut self.pending, rest);
            let seq = self.pending_seq;
            self.pending_seq += chunk.len() as u64;
            match self.emit(seq, chunk) {
                Flush::Base => {
                    out.push(Flush::Base);
                    return out;
                }
                f => out.push(f),
            }
            if self.pending.is_empty() {
                self.first_at = None;
            } else {
                self.first_at = Some(now);
            }
        }
        out
    }

    pub fn tick(&mut self, now: Instant) -> Option<Flush> {
        let due = match (self.first_at, self.last_at) {
            (Some(first), Some(last)) => now.duration_since(last) >= FLUSH_IDLE || now.duration_since(first) >= FLUSH_MAX_AGE,
            _ => false,
        };
        if due && !self.pending.is_empty() {
            self.flush_now()
        } else {
            None
        }
    }

    pub fn flush_now(&mut self) -> Option<Flush> {
        if self.pending.is_empty() {
            return None;
        }
        let chunk = std::mem::take(&mut self.pending);
        self.first_at = None;
        Some(self.emit(self.pending_seq, chunk))
    }

    fn emit(&mut self, seq: u64, chunk: Vec<u8>) -> Flush {
        if self.seg_total + chunk.len() > SEGMENTS_LIMIT {
            self.based();
            return Flush::Base;
        }
        self.seg_total += chunk.len();
        Flush::Segment { seq, data: chunk }
    }

    fn based(&mut self) {
        self.pending.clear();
        self.first_at = None;
        self.last_at = None;
        self.seg_total = 0;
        self.next_seq = None;
    }

    pub fn based_at(&mut self, seq: u64) {
        self.based();
        self.next_seq = Some(seq);
    }

    pub fn segment_bytes(&self) -> usize {
        self.seg_total
    }
}

pub fn timestamp_ms() -> u64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const U: &str = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";

    fn km_in(dir: &Path) -> KeyManager {
        KeyManager::open(Box::new(FileKeyStore { path: dir.join(KEY_FILE) }), &dir.join(COUNTER_FILE)).unwrap()
    }

    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().to_owned();
        (t, p)
    }

    #[test]
    fn scrollback_every_record_starts_with_the_32_byte_header() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 100, b"\x1bcbase row\r\n").unwrap();
        for i in 0..5u64 {
            w.append(&mut km, 100 + i * 10, b"0123456789").unwrap();
        }
        let bytes = read_file(w.path()).unwrap();
        let mut at = 0;
        let mut n = 0;
        while at < bytes.len() {
            let r = &bytes[at..];
            assert_eq!(&r[..4], b"MUSB", "magic");
            assert_eq!(u16::from_le_bytes([r[4], r[5]]), SCHEMA, "schema");
            assert_eq!(u64::from_le_bytes(r[8..16].try_into().unwrap()), km.key_id(), "key id");
            assert_eq!(&r[28..32], &[0, 0, 0, 0], "reserved");
            let ct = u32::from_le_bytes(r[32..36].try_into().unwrap()) as usize;
            at += HEADER_LEN + FRAME_LEN + ct;
            n += 1;
        }
        assert_eq!(n, 6);
        assert_eq!(at, bytes.len());
        let p = parse_records(&bytes, U, km.ring());
        assert!(!p.bad_tail);
        assert_eq!(p.records.len(), 6);
        assert_eq!(p.records[0].flags & FLAG_BASE, FLAG_BASE);
        assert_eq!(p.records[3].seq, 120);
    }

    #[test]
    fn scrollback_ten_thousand_writes_use_ten_thousand_distinct_nonces() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let mut seen = HashSet::new();
        for i in 0..10_000u64 {
            let rec = seal_record(&mut km, U, i, i, 0, b"x").unwrap();
            assert!(seen.insert(rec[16..28].to_vec()), "nonce repeated at write {i}");
        }
        assert_eq!(seen.len(), 10_000);
    }

    #[test]
    fn scrollback_key_rotates_at_the_threshold_before_the_next_write() {
        let (_t, d) = scratch();
        let store = || Box::new(FileKeyStore { path: d.join(KEY_FILE) });
        let mut km = KeyManager::open_with(store(), &d.join(COUNTER_FILE), 5, 2).unwrap();
        let first = km.key_id();
        for _ in 0..5 {
            let rec = seal_record(&mut km, U, 0, 0, 0, b"x").unwrap();
            assert_eq!(u64::from_le_bytes(rec[8..16].try_into().unwrap()), first);
        }
        assert_eq!(km.writes(), 5);
        let rec = seal_record(&mut km, U, 0, 0, 0, b"x").unwrap();
        let second = u64::from_le_bytes(rec[8..16].try_into().unwrap());
        assert_eq!(second, first + 1, "the sixth write uses a new key");
        assert_eq!(km.epoch(), 1);
        assert_eq!(km.writes(), 1);
        // The predecessor stays readable; the stored ring holds both.
        let ring = FileKeyStore { path: d.join(KEY_FILE) }.load().unwrap().unwrap();
        assert!(ring.get(first).is_some() && ring.get(second).is_some());
    }

    #[test]
    fn scrollback_counter_after_restart_is_never_lower() {
        let (_t, d) = scratch();
        let store = || Box::new(FileKeyStore { path: d.join(KEY_FILE) });
        let mut km = KeyManager::open_with(store(), &d.join(COUNTER_FILE), 1 << 40, 8).unwrap();
        for _ in 0..13 {
            seal_record(&mut km, U, 0, 0, 0, b"x").unwrap();
        }
        let before = km.writes();
        let id = km.key_id();
        drop(km);
        let km = KeyManager::open_with(store(), &d.join(COUNTER_FILE), 1 << 40, 8).unwrap();
        assert_eq!(km.key_id(), id, "same key after a restart");
        assert!(km.writes() >= before, "counter {} < {before}", km.writes());
        assert_eq!(km.writes(), 16, "skips ahead to the persisted step");
        // A key whose counter is lost is retired, not reused from zero.
        std::fs::remove_file(d.join(COUNTER_FILE)).unwrap();
        let km = KeyManager::open_with(store(), &d.join(COUNTER_FILE), 1 << 40, 8).unwrap();
        assert_eq!(km.key_id(), id + 1);
    }

    #[test]
    fn scrollback_truncated_tail_is_cut_and_the_rest_replayed() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 6, b"base\r\n").unwrap();
        w.append(&mut km, 6, b"one\r\n").unwrap();
        w.append(&mut km, 11, b"two\r\n").unwrap();
        let full = std::fs::metadata(w.path()).unwrap().len();
        // A crash mid-write: the last record is cut short.
        let f = OpenOptions::new().write(true).open(w.path()).unwrap();
        f.set_len(full - 7).unwrap();
        let r = read_and_repair(w.path(), U, km.ring()).unwrap().unwrap();
        assert_eq!(r.base, b"base\r\n");
        assert_eq!(r.segments, vec![(6, b"one\r\n".to_vec())]);
        assert_eq!(r.end_seq, 11);
        let cut = std::fs::metadata(w.path()).unwrap().len();
        assert!(cut < full - 7, "the torn record is removed from disk");
        assert_eq!(parse_records(&read_file(w.path()).unwrap(), U, km.ring()).bad_tail, false);
    }

    #[test]
    fn scrollback_unauthenticated_tail_is_cut() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 6, b"base\r\n").unwrap();
        w.append(&mut km, 6, b"one\r\n").unwrap();
        w.append(&mut km, 11, b"two\r\n").unwrap();
        let mut b = read_file(w.path()).unwrap();
        let last = b.len() - 3;
        b[last] ^= 0x55;
        std::fs::write(w.path(), &b).unwrap();
        let r = read_and_repair(w.path(), U, km.ring()).unwrap().unwrap();
        assert_eq!(r.segments.len(), 1, "replayed up to the last good record");
        // A file bound to another session (AAD) does not authenticate at all and is removed.
        let other = "11111111-2222-4333-8444-555555555555";
        std::fs::copy(w.path(), dir.join(format!("{other}.bin"))).unwrap();
        assert!(read_and_repair(&dir.join(format!("{other}.bin")), other, km.ring()).unwrap().is_none());
        assert!(!dir.join(format!("{other}.bin")).exists());
        // Records reordered are refused: the index is authenticated.
        let p = parse_records(&b, U, km.ring());
        assert_eq!(p.records.len(), 2);
    }

    #[test]
    fn scrollback_enospc_removes_the_file_and_marks_unavailable() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 6, b"base\r\n").unwrap();
        w.append(&mut km, 6, b"one\r\n").unwrap();
        w.fail_next = Some(libc::ENOSPC);
        let e = w.append(&mut km, 11, b"two\r\n").unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENOSPC));
        assert!(!w.path().exists(), "partial file removed");
        assert!(w.unavailable());
        // Output keeps flowing: later writes return at once and write nothing.
        let t = Instant::now();
        for i in 0..100 {
            w.append(&mut km, 20 + i, b"more").unwrap();
        }
        w.write_base(&mut km, 999, b"base").unwrap();
        assert!(t.elapsed() < Duration::from_millis(50));
        assert!(!w.path().exists());
        // ENOSPC on the base itself: the previous file is not left half-written either.
        let mut w2 = FileWriter::new(&dir, "11111111-2222-4333-8444-555555555555").unwrap();
        w2.fail_next = Some(libc::ENOSPC);
        assert!(w2.write_base(&mut km, 0, b"x").is_err());
        assert!(!w2.path().exists());
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".tmp-")), "no temp left");
    }

    #[test]
    fn scrollback_replay_ends_with_the_mode_reset_and_the_restored_line() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        // Device-attribute and status queries are stored like any output; the gate in muyad keeps them unanswered.
        w.write_base(&mut km, 14, b"\x1bcprompt$ \x1b[c").unwrap();
        w.append(&mut km, 14, b"\x1b[6n\x1b[>c\x1b[?1049h").unwrap();
        let r = read_and_repair(w.path(), U, km.ring()).unwrap().unwrap();
        let s = r.stream();
        let mut tail = MODE_RESET.to_vec();
        tail.extend_from_slice(RESTORED_LINE);
        assert!(s.ends_with(&tail));
        assert!(s.starts_with(b"\x1bcprompt$ \x1b[c\x1b[6n"));
        assert!(String::from_utf8_lossy(RESTORED_LINE).contains("\u{2014} restored \u{2014}"));
        assert!(std::str::from_utf8(MODE_RESET).unwrap().contains("\x1b[?1049l"));
    }

    #[test]
    fn scrollback_base_is_bounded_and_cut_at_a_row_boundary() {
        let mut stream = b"\x1bc\x1b[?2004h".to_vec();
        for i in 0..40_000 {
            stream.extend_from_slice(format!("row {i:06} {}\r\n", "x".repeat(40)).as_bytes());
        }
        stream.extend_from_slice(b"\x1b[24;1H");
        assert!(stream.len() > SCROLLBACK_PERSIST_BYTES);
        let b = bound_base(&stream, SCROLLBACK_PERSIST_BYTES);
        assert!(b.len() <= SCROLLBACK_PERSIST_BYTES, "{} bytes", b.len());
        assert!(b.starts_with(b"\x1bcrow "), "starts with a reset and a whole row");
        assert!(b.ends_with(b"row 039999 xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n\x1b[24;1H"), "newest rows kept");
        // A short stream is kept whole; a stream without any row boundary in reach keeps the reset only.
        assert_eq!(bound_base(b"\x1bcabc", 100), b"\x1bcabc");
        assert_eq!(bound_base(&vec![b'x'; 300], 100), b"\x1bc");
        // Written through the writer, the base record never exceeds the bound either.
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 0, &stream).unwrap();
        let r = read_and_repair(w.path(), U, km.ring()).unwrap().unwrap();
        assert!(r.base.len() <= SCROLLBACK_PERSIST_BYTES);
        assert!(std::fs::metadata(w.path()).unwrap().len() as usize <= SCROLLBACK_PERSIST_BYTES + HEADER_LEN + FRAME_LEN + TAG_LEN);
    }

    #[test]
    fn scrollback_compacts_before_segments_exceed_one_mib() {
        let mut p = FlushPolicy::default();
        let t0 = Instant::now();
        let mut seq = 0u64;
        let mut seg_total = 0usize;
        let mut bases = 0;
        // 5 MiB of output in 4 KiB chunks, with timer ticks in between.
        for i in 0..1280 {
            let chunk = vec![b'a' + (i % 26) as u8; 4096];
            let now = t0 + Duration::from_millis(i as u64 * 10);
            let mut due = p.push(seq, &chunk, now);
            due.extend(p.tick(now + Duration::from_secs(3)));
            seq += chunk.len() as u64;
            for f in due {
                match f {
                    Flush::Segment { data, .. } => {
                        assert!(data.len() <= SEGMENT_MAX);
                        seg_total += data.len();
                        assert!(seg_total <= SEGMENTS_LIMIT, "segments reached {seg_total} before a compaction");
                    }
                    Flush::Base => {
                        bases += 1;
                        seg_total = 0;
                    }
                }
            }
        }
        assert!(bases >= 4, "{bases} compactions for 5 MiB");
        assert_eq!(p.segment_bytes(), seg_total);
    }

    #[test]
    fn scrollback_flush_cadence_idle_and_max_age() {
        let mut p = FlushPolicy::default();
        let t0 = Instant::now();
        assert!(p.push(0, b"hello", t0).is_empty());
        assert_eq!(p.tick(t0 + Duration::from_millis(1900)), None);
        assert_eq!(p.tick(t0 + FLUSH_IDLE), Some(Flush::Segment { seq: 0, data: b"hello".to_vec() }));
        // A session that never pauses for 2 s is still flushed every 5 s.
        let mut t = t0 + Duration::from_secs(10);
        let start = t;
        let mut seq = 5;
        let mut flushed_at = None;
        while flushed_at.is_none() {
            p.push(seq, b"x", t);
            seq += 1;
            t += Duration::from_millis(500);
            if p.tick(t).is_some() {
                flushed_at = Some(t);
            }
        }
        assert!(flushed_at.unwrap().duration_since(start) <= FLUSH_MAX_AGE + Duration::from_millis(500));
    }

    #[test]
    fn scrollback_files_are_private() {
        let (_t, d) = scratch();
        std::fs::create_dir(d.join(DIR_NAME)).unwrap();
        std::fs::set_permissions(d.join(DIR_NAME), std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 0, b"x").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700, "an existing wider directory is tightened");
        assert_eq!(mode(w.path()), 0o600);
        assert_eq!(mode(&d.join(KEY_FILE)), 0o600);
        assert_eq!(mode(&d.join(COUNTER_FILE)), 0o600);
        // Nothing but ciphertext: the plaintext never appears in the file.
        let mut w2 = FileWriter::new(&dir, "11111111-2222-4333-8444-555555555555").unwrap();
        w2.write_base(&mut km, 20, b"MARKER-PLAINTEXT-123").unwrap();
        w2.append(&mut km, 20, b"MARKER-PLAINTEXT-456").unwrap();
        let raw = read_file(w2.path()).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"MARKER-"));
        // Close removes it; paths are only ever built from a uuid.
        w2.discard().unwrap();
        assert!(!dir.join("11111111-2222-4333-8444-555555555555.bin").exists());
        assert!(FileWriter::new(&dir, "../../etc/passwd").is_err());
        assert!(remove(&dir, "x/../y").is_err());
    }

    #[test]
    fn scrollback_key_source_selection() {
        let d = Path::new("/state");
        // Builds without a Team ID never select the Keychain (AC43).
        assert_eq!(select_key_source(None, true, false, d, KEYCHAIN_SERVICE), KeySource::File { path: d.join(KEY_FILE) });
        assert_eq!(select_key_source(Some(""), true, false, d, KEYCHAIN_SERVICE), KeySource::File { path: d.join(KEY_FILE) });
        assert_eq!(
            select_key_source(Some("TEAMID1234"), false, false, d, KEYCHAIN_SERVICE),
            KeySource::Keychain { service: KEYCHAIN_SERVICE.into() }
        );
        // A signed build whose Team ID could not be read: no key, and never a key file (§7).
        assert_eq!(select_key_source(None, false, false, d, KEYCHAIN_SERVICE), KeySource::None);
        // The test hook means no key at all, whatever the signature (AC27).
        assert_eq!(select_key_source(None, true, true, d, KEYCHAIN_SERVICE), KeySource::None);
        assert_eq!(select_key_source(Some("TEAMID1234"), false, true, d, KEYCHAIN_SERVICE), KeySource::None);
        assert!(KeySource::None.store().is_none());
    }

    #[test]
    fn scrollback_key_ring_bytes_round_trip_and_debug_hides_keys() {
        let r = KeyRing::generate(7).rotated();
        let back = KeyRing::from_bytes(&r.to_bytes()).unwrap();
        assert_eq!(back.current_id(), 8);
        assert_eq!(back.get(7), r.get(7));
        assert_eq!(format!("{r:?}"), "KeyRing(ids [7, 8])");
        assert!(KeyRing::from_bytes(b"\x02\x00\x01\x00").is_err());
    }

    #[test]
    fn scrollback_newer_schema_files_are_left_untouched() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 0, b"base").unwrap();
        let mut b = read_file(w.path()).unwrap();
        b[4] = 9; // schema 9: written by a later build (a rollback made this one the old reader)
        std::fs::write(w.path(), &b).unwrap();
        let e = read_and_repair(w.path(), U, km.ring()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
        assert_eq!(read_file(w.path()).unwrap(), b, "not cut, not removed");
        let mut w2 = FileWriter::new(&dir, U).unwrap();
        assert!(w2.write_base(&mut km, 0, b"mine").is_err());
        assert!(w2.unavailable());
        assert_eq!(read_file(w2.path()).unwrap(), b, "not replaced by this build's base");
        // A newer counter file is not overwritten either: no key, persistence off.
        let newer = br#"{"schema":2,"key_id":9,"writes":5,"more":true}"#;
        std::fs::write(d.join(COUNTER_FILE), newer).unwrap();
        assert!(KeyManager::open(Box::new(FileKeyStore { path: d.join(KEY_FILE) }), &d.join(COUNTER_FILE)).is_err());
        assert_eq!(std::fs::read(d.join(COUNTER_FILE)).unwrap(), newer);
    }

    #[test]
    fn scrollback_a_gap_in_output_rebases_and_the_reader_stops_at_one() {
        let mut p = FlushPolicy::default();
        let t0 = Instant::now();
        p.based_at(100);
        assert!(p.push(100, b"abc", t0).is_empty());
        assert_eq!(p.push(200, b"lost-before", t0), vec![Flush::Base], "output 103..200 never arrived");
        p.based_at(211);
        assert!(p.push(211, b"ok", t0).is_empty());
        // On disk, a segment that does not continue the previous one ends the replay there.
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 10, b"base").unwrap();
        w.append(&mut km, 10, b"0123").unwrap();
        w.append(&mut km, 50, b"gap").unwrap();
        let r = read_and_repair(w.path(), U, km.ring()).unwrap().unwrap();
        assert_eq!(r.segments, vec![(10, b"0123".to_vec())]);
        assert_eq!(r.end_seq, 14);
    }

    #[test]
    fn scrollback_key_file_not_private_to_this_user_is_refused() {
        let (_t, d) = scratch();
        let path = d.join(KEY_FILE);
        drop(km_in(&d));
        let good = FileKeyStore { path: path.clone() }.load().unwrap().unwrap();
        // Readable by the group: someone may hold the key, so it is not used.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let e = FileKeyStore { path: path.clone() }.load().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        assert!(KeyManager::open(Box::new(FileKeyStore { path: path.clone() }), &d.join(COUNTER_FILE)).is_err(), "never silently replaced");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        // A symlink to a key file elsewhere (even a private one) is refused, not followed.
        let elsewhere = d.join("planted.key");
        std::fs::rename(&path, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        let e = FileKeyStore { path: path.clone() }.load().unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&elsewhere, &path).unwrap();
        assert_eq!(FileKeyStore { path }.load().unwrap().unwrap().current_id(), good.current_id());
    }

    #[test]
    fn scrollback_temps_are_fresh_private_files_and_dead_writers_leftovers_are_swept() {
        let (_t, d) = scratch();
        let target = d.join("x.json");
        let (a, _fa) = create_private_temp(&target).unwrap();
        let (b, _fb) = create_private_temp(&target).unwrap();
        assert_ne!(a, b, "unique per call");
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o600);
        // A pid that cannot be running (above the macOS pid limit): its temp is a crash leftover.
        let dead = d.join(".x.json.tmp-999999-0-00000000");
        std::fs::write(&dead, b"old").unwrap();
        sweep_temps(&target);
        assert!(!dead.exists(), "a dead writer's temp is removed");
        assert!(a.exists() && b.exists(), "this process's temps are kept");
        atomic_write_private(&target, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        // A crash mid-base leaves `.<uuid>.bin.tmp-<pid>-…` in scrollback/: the next start's ensure_dir removes it.
        let sb = ensure_dir(&d).unwrap();
        let left = sb.join(format!(".{U}.bin.tmp-999999-3-0000abcd"));
        std::fs::write(&left, b"half a base").unwrap();
        let live = sb.join(format!(".{U}.bin.tmp-{}-4-0000abcd", std::process::id()));
        std::fs::write(&live, b"in progress").unwrap();
        ensure_dir(&d).unwrap();
        assert!(!left.exists() && live.exists());
    }

    #[test]
    fn scrollback_two_managers_never_mint_two_keys_under_one_id() {
        let (_t, d) = scratch();
        let store = || Box::new(FileKeyStore { path: d.join(KEY_FILE) });
        let mut a = KeyManager::open_with(store(), &d.join(COUNTER_FILE), 1, 1 << 20).unwrap();
        let mut b = KeyManager::open_with(store(), &d.join(COUNTER_FILE), 1, 1 << 20).unwrap();
        assert_eq!(a.key_id(), b.key_id());
        seal_record(&mut a, U, 0, 0, FLAG_BASE, b"from a").unwrap();
        seal_record(&mut b, U, 0, 0, FLAG_BASE, b"from b").unwrap();
        // Both rotate on their second write; the second rotation builds on the first instead of reusing its id.
        let ra2 = seal_record(&mut a, U, 0, 0, FLAG_BASE, b"a2").unwrap();
        let rb2 = seal_record(&mut b, U, 0, 0, FLAG_BASE, b"b2").unwrap();
        assert_ne!(a.key_id(), b.key_id(), "two rotations, two ids");
        let ring = FileKeyStore { path: d.join(KEY_FILE) }.load().unwrap().unwrap();
        for rec in [&ra2, &rb2] {
            assert_eq!(parse_records(rec, U, &ring).records.len(), 1, "readable with the stored ring");
        }
    }

    #[test]
    fn scrollback_oversized_file_is_refused_before_parsing_and_left_untouched() {
        let (_t, d) = scratch();
        let mut km = km_in(&d);
        let dir = ensure_dir(&d).unwrap();
        let mut w = FileWriter::new(&dir, U).unwrap();
        w.write_base(&mut km, 0, b"base\r\n").unwrap();
        let path = w.path().to_owned();
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_len(MAX_FILE_BYTES + 1).unwrap();
        let e = read_and_repair(&path, U, km.ring()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
        assert_eq!(std::fs::metadata(&path).unwrap().len(), MAX_FILE_BYTES + 1, "not truncated");
        // The bound covers the largest file this build writes: a base plus a full segment budget in 1-byte records.
        assert!(MAX_FILE_BYTES as usize >= HEADER_LEN + FRAME_LEN + SCROLLBACK_PERSIST_BYTES + TAG_LEN + SEGMENTS_LIMIT * (1 + RECORD_OVERHEAD));
    }

    #[test]
    fn scrollback_facts_mac_verifies_under_its_key_and_nothing_else() {
        let ring = KeyRing::generate(1);
        let (id, tag) = ring.facts_mac(b"facts");
        assert!(ring.facts_verify(id, b"facts", &tag));
        assert!(!ring.facts_verify(id, b"factz", &tag), "other facts");
        assert!(!ring.facts_verify(id + 1, b"facts", &tag), "unknown key id");
        assert!(!KeyRing::generate(1).facts_verify(id, b"facts", &tag), "another key");
        let next = ring.rotated();
        assert!(next.facts_verify(id, b"facts", &tag), "the predecessor still verifies after one rotation");
        assert!(!next.facts_verify(id, b"facts", &tag[..31]), "a short tag");
    }

    // GR-8: an e2e build with no absolute keychain path must fail before any keychain (and so the login one) is opened.
    #[cfg(feature = "e2e")]
    #[test]
    fn e2e_keystore_refuses_without_absolute_keychain_path() {
        let ks = KeychainKeyStore { service: "com.staunch.muya.e2e.unit-test".into() };
        for v in [None, Some(""), Some("e2e.keychain-db"), Some("~/kc/e2e.keychain-db")] {
            match v {
                Some(v) => std::env::set_var(E2E_KEYCHAIN_ENV, v),
                None => std::env::remove_var(E2E_KEYCHAIN_ENV),
            }
            let err = ks.load().expect_err("load must refuse");
            assert!(err.to_string().contains("is not an absolute path"), "{v:?}: {err}");
            let err = ks.store(&KeyRing::generate(1)).expect_err("store must refuse");
            assert!(err.to_string().contains("is not an absolute path"), "{v:?}: {err}");
        }
        std::env::remove_var(E2E_KEYCHAIN_ENV);
    }
}
