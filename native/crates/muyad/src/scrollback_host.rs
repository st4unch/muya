//! muyad's side of the encrypted scrollback (P2.4): one I/O thread owns every file so an fsync never stalls output;
//! a full queue skips writes until the session re-bases, a failed write drops that session's file (D24 `ENOSPC`).

use muya_core::scrollback::{self, FileWriter, KeyManager, KeySource, Replay};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Bounds the memory held for a slow disk (bases <= 1 MiB, segments <= 64 KiB).
const QUEUE: usize = 128;
/// D24: then persistence stays off until the next start.
const KEY_RETRIES: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(5), Duration::from_secs(30)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Pending,
    Ready,
    Unavailable,
}

pub enum Job {
    Base { uuid: String, seq: u64, snapshot: Vec<u8> },
    Segment { uuid: String, seq: u64, data: Vec<u8> },
    Discard { uuid: String, closed: bool },
    /// Answered once every job queued before it is done (a restore reads behind it).
    Barrier(std::sync::mpsc::Sender<()>),
    #[cfg(feature = "test-hooks")]
    FailNext { uuid: String, errno: i32 },
    /// Holds the I/O thread, as a slow disk would (queue-full tests).
    #[cfg(feature = "test-hooks")]
    Stall { ms: u64 },
}

/// Outcome of the start-time scrollback GC (P3.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gc {
    /// The registry is missing, unparsable or of another schema: nothing can be judged an orphan.
    Skipped,
    /// Another process holds the registry lock: skipped rather than stall the start.
    Busy,
    Deleted(Vec<String>),
}

/// Once, after the first link: removes `<uuid>.bin` named neither by `known` (the in-memory registry and what ptyd
/// listed) nor by the same-schema registry file. The registry lock is held across read and delete.
pub fn gc_orphans(state_dir: &Path, known: &HashSet<String>) -> Gc {
    let reg = state_dir.join(crate::registry::REGISTRY_FILE);
    let _lock = match scrollback::try_lock_file(&state_dir.join(crate::registry::REGISTRY_LOCK_FILE)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            eprintln!("muyad: scrollback GC skipped: the session registry is locked by another process");
            return Gc::Busy;
        }
        Err(_) => return Gc::Skipped,
    };
    let Some(on_disk) = crate::registry::known_uuids(&reg) else {
        eprintln!("muyad: scrollback GC skipped: the session registry is missing, unreadable or newer");
        return Gc::Skipped;
    };
    let dir = state_dir.join(scrollback::DIR_NAME);
    let mut gone = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(uuid) = name.strip_suffix(".bin") else { continue };
        if !muya_proto::is_uuid(uuid) || known.contains(uuid) || on_disk.contains(uuid) || !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        if std::fs::remove_file(e.path()).is_ok() {
            gone.push(uuid.to_owned());
        }
    }
    if !gone.is_empty() {
        eprintln!("muyad: scrollback GC removed {} file(s) no registry entry names", gone.len());
    }
    Gc::Deleted(gone)
}

pub struct Hub {
    dir: PathBuf,
    key: Mutex<KeyState>,
    key_cv: Condvar,
    km: Mutex<Option<KeyManager>>,
    tx: SyncSender<Job>,
    failed: Mutex<HashSet<String>>,
    /// A write was skipped for a full queue: no segment until the session queues a new base.
    rebase: Mutex<HashSet<String>>,
    epoch: std::sync::atomic::AtomicU64,
}

impl Hub {
    /// Starts the key fetch and the I/O thread. With [`KeySource::None`] nothing is ever written under `scrollback/`.
    pub fn start(state_dir: &Path, source: KeySource) -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::sync_channel(QUEUE);
        let hub = Arc::new(Self {
            dir: state_dir.join(scrollback::DIR_NAME),
            key: Mutex::new(KeyState::Pending),
            key_cv: Condvar::new(),
            km: Mutex::new(None),
            tx,
            failed: Mutex::new(HashSet::new()),
            rebase: Mutex::new(HashSet::new()),
            epoch: Default::default(),
        });
        let counter = state_dir.join(scrollback::COUNTER_FILE);
        let state_dir = state_dir.to_owned();
        let h = hub.clone();
        let _ = std::thread::Builder::new().name("scrollback-key".into()).spawn(move || h.load_key(&state_dir, source, &counter));
        let h = hub.clone();
        let _ = std::thread::Builder::new().name("scrollback-io".into()).spawn(move || h.run(rx));
        hub
    }

    fn set_key(&self, s: KeyState) {
        *self.key.lock().unwrap() = s;
        self.key_cv.notify_all();
    }

    fn load_key(&self, state_dir: &Path, source: KeySource, counter: &Path) {
        let Some(_) = source.store() else {
            eprintln!("muyad: scrollback key unavailable: terminal output is not persisted");
            return self.set_key(KeyState::Unavailable);
        };
        let mut delays = KEY_RETRIES.iter();
        loop {
            let opened = scrollback::ensure_dir(state_dir).and_then(|_| KeyManager::open(source.store().expect("checked"), counter));
            match opened {
                Ok(km) => {
                    *self.km.lock().unwrap() = Some(km);
                    return self.set_key(KeyState::Ready);
                }
                Err(e) => match delays.next() {
                    Some(d) => {
                        eprintln!("muyad: scrollback key not available yet ({e}); retrying in {d:?}");
                        std::thread::sleep(*d);
                    }
                    None => {
                        eprintln!("muyad: scrollback key not available ({e}): persistence off until the next start");
                        return self.set_key(KeyState::Unavailable);
                    }
                },
            }
        }
    }

    pub fn key_state(&self) -> KeyState {
        *self.key.lock().unwrap()
    }

    pub fn wait_key(&self, limit: Duration) -> KeyState {
        let g = self.key.lock().unwrap();
        let (g, _) = self.key_cv.wait_timeout_while(g, limit, |s| *s == KeyState::Pending).unwrap();
        *g
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// MAC of registry resume facts under the scrollback key; `None` while no key is loaded.
    pub fn facts_mac(&self, msg: &[u8]) -> Option<(u64, [u8; 32])> {
        self.km.lock().unwrap().as_ref().map(|km| km.ring().facts_mac(msg))
    }

    pub fn facts_verify(&self, id: u64, msg: &[u8], tag: &[u8]) -> bool {
        self.km.lock().unwrap().as_ref().is_some_and(|km| km.ring().facts_verify(id, msg, tag))
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn session_failed(&self, uuid: &str) -> bool {
        self.failed.lock().unwrap().contains(uuid)
    }

    pub fn output(&self) -> &'static str {
        match self.key_state() {
            KeyState::Ready => "restored",
            _ => "unavailable",
        }
    }

    fn mark_failed(&self, uuid: &str) {
        if self.failed.lock().unwrap().insert(uuid.to_owned()) {
            eprintln!("muyad: session {uuid}: output persistence off");
        }
    }

    pub fn needs_rebase(&self, uuid: &str) -> bool {
        self.rebase.lock().unwrap().contains(uuid)
    }

    pub fn rebased(&self, uuid: &str) {
        self.rebase.lock().unwrap().remove(uuid);
    }

    /// Never waits: a full queue is backpressure, not a failure, so the write is skipped and a re-base requested.
    /// `false` when the job was not queued.
    pub fn submit(self: &Arc<Self>, job: Job) -> bool {
        let uuid = match &job {
            Job::Base { uuid, .. } | Job::Segment { uuid, .. } | Job::Discard { uuid, .. } => Some(uuid.clone()),
            #[cfg(feature = "test-hooks")]
            Job::FailNext { uuid, .. } => Some(uuid.clone()),
            #[cfg(feature = "test-hooks")]
            Job::Stall { .. } => None,
            Job::Barrier(_) => None,
        };
        if uuid.as_deref().is_some_and(|u| self.session_failed(u)) && !matches!(job, Job::Discard { .. }) {
            return false;
        }
        match self.tx.try_send(job) {
            Ok(()) => true,
            Err(TrySendError::Full(Job::Discard { uuid, closed })) => {
                self.discard_later(uuid, closed);
                true
            }
            Err(TrySendError::Full(_)) => {
                if let Some(u) = uuid {
                    self.rebase.lock().unwrap().insert(u);
                }
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    fn discard_later(self: &Arc<Self>, uuid: String, closed: bool) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Job::Discard { uuid, closed });
        });
    }

    /// Explicit Close; may wait, so it stays behind the session's earlier writes.
    pub fn discard(&self, uuid: &str) {
        self.rebase.lock().unwrap().remove(uuid);
        let _ = self.tx.send(Job::Discard { uuid: uuid.to_owned(), closed: true });
    }

    fn run(self: Arc<Self>, rx: Receiver<Job>) {
        let mut writers: HashMap<String, FileWriter> = HashMap::new();
        #[cfg(feature = "test-hooks")]
        let mut fail_next: HashMap<String, i32> = HashMap::new();
        while let Ok(job) = rx.recv() {
            if let Job::Barrier(done) = job {
                let _ = done.send(());
                continue;
            }
            #[cfg(feature = "test-hooks")]
            if let Job::Stall { ms } = job {
                std::thread::sleep(Duration::from_millis(ms));
                continue;
            }
            if self.key_state() != KeyState::Ready {
                if let Job::Discard { uuid, .. } = job {
                    let _ = scrollback::remove(&self.dir, &uuid);
                }
                continue;
            }
            let mut km = self.km.lock().unwrap();
            let Some(km) = km.as_mut() else { continue };
            let epoch = km.epoch();
            match job {
                Job::Base { uuid, seq, snapshot } => {
                    if self.session_failed(&uuid) {
                        continue;
                    }
                    let w = match writers.remove(&uuid) {
                        Some(w) => w,
                        None => match FileWriter::new(&self.dir, &uuid) {
                            Ok(w) => w,
                            Err(_) => continue,
                        },
                    };
                    let mut w = w;
                    #[cfg(feature = "test-hooks")]
                    {
                        w.fail_next = fail_next.remove(&uuid);
                    }
                    match w.write_base(km, seq, &snapshot) {
                        Ok(()) => {
                            writers.insert(uuid, w);
                        }
                        Err(e) => {
                            eprintln!("muyad: session {uuid}: scrollback base not written ({e})");
                            self.mark_failed(&uuid);
                        }
                    }
                }
                Job::Segment { uuid, seq, data } => {
                    let Some(w) = writers.get_mut(&uuid) else { continue };
                    #[cfg(feature = "test-hooks")]
                    if let Some(errno) = fail_next.remove(&uuid) {
                        w.fail_next = Some(errno);
                    }
                    if let Err(e) = w.append(km, seq, &data) {
                        eprintln!("muyad: session {uuid}: scrollback segment not written ({e})");
                        writers.remove(&uuid);
                        self.mark_failed(&uuid);
                    }
                }
                Job::Discard { uuid, closed } => {
                    match writers.remove(&uuid) {
                        Some(w) => {
                            let _ = w.discard();
                        }
                        None => {
                            let _ = scrollback::remove(&self.dir, &uuid);
                        }
                    }
                    if closed {
                        self.failed.lock().unwrap().remove(&uuid);
                    }
                }
                #[cfg(feature = "test-hooks")]
                Job::FailNext { uuid, errno } => {
                    fail_next.insert(uuid, errno);
                }
                #[cfg(feature = "test-hooks")]
                Job::Stall { .. } => {}
                Job::Barrier(_) => {}
            }
            if km.epoch() != epoch {
                self.epoch.store(km.epoch(), std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    /// Waits (bounded) until every write queued so far is on disk.
    pub fn sync(&self) {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.tx.send(Job::Barrier(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
    }

    /// Call before the restored session spawns: its first base replaces the file.
    pub fn read(&self, uuid: &str) -> Option<Replay> {
        if self.key_state() != KeyState::Ready {
            return None;
        }
        let km = self.km.lock().unwrap();
        let ring = km.as_ref()?.ring();
        let path = scrollback::file_path(&self.dir, uuid).ok()?;
        scrollback::read_and_repair(&path, uuid, ring).unwrap_or_else(|e| {
            eprintln!("muyad: session {uuid}: stored output unreadable ({e})");
            None
        })
    }
}
