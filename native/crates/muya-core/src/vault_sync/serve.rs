//! The serving side of a sync connection and a `SyncTransport` over any byte stream (PRD §6.4, §6.8).
//! One stream carries one request; the peer's every word is checked against a freshly scanned manifest.

use super::engine::{local_manifest, SyncState};
use super::group::{on_claim, ClaimReply, GroupState};
use super::manifest::{open_nofollow, Entry, Manifest};
use super::path::{is_excluded, resolve_in, RelPath};
use super::scan::Limits;
use super::transport::{SyncTransport, TransportError};
use super::wire::{read_file_body, read_request, read_response, write_request, write_response, Request, Response, WireError, PROTO};
use std::time::Duration;
use sha2::{Digest, Sha256};
use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;
use tokio::sync::Semaphore;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

const CHUNK: usize = 256 * 1024;
/// A request frame must arrive within this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The header of a response; generous because a manifest scan can take a while.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
/// Between two reads of a file body.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Fails a write that makes no progress for `IDLE_TIMEOUT`; a slow but moving link is never cut off.
/// Without it a peer that stops reading holds a serve permit for as long as the connection lives.
struct StallGuard<'a, S> {
    inner: &'a mut S,
    stall: Pin<Box<tokio::time::Sleep>>,
    armed: bool,
}

impl<'a, S> StallGuard<'a, S> {
    fn new(inner: &'a mut S) -> Self {
        StallGuard { inner, stall: Box::pin(tokio::time::sleep(IDLE_TIMEOUT)), armed: false }
    }

    fn settle<T>(&mut self, cx: &mut Context<'_>, polled: Poll<std::io::Result<T>>) -> Poll<std::io::Result<T>> {
        if polled.is_ready() {
            self.armed = false;
            return polled;
        }
        if !self.armed {
            self.stall.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
            self.armed = true;
        }
        match self.stall.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(std::io::ErrorKind::TimedOut.into())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for StallGuard<'_, S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let polled = Pin::new(&mut *self.inner).poll_write(cx, buf);
        self.settle(cx, polled)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let polled = Pin::new(&mut *self.inner).poll_flush(cx);
        self.settle(cx, polled)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let polled = Pin::new(&mut *self.inner).poll_shutdown(cx);
        self.settle(cx, polled)
    }
}

pub struct Local {
    pub root: PathBuf,
    pub state: SyncState,
    pub limits: Limits,
    pub vault_id: String,
    /// Addresses this device can be reached at, offered to the peer in `hello`.
    pub addrs: Vec<String>,
    /// Bounds the scans and file reads that peers can start at the same time.
    permits: Semaphore,
    scan_ttl: Duration,
    scanned: Mutex<Option<(Instant, Manifest)>>,
    /// Bumped by `forget_scan`; a scan that began before the bump must not be cached.
    scan_gen: AtomicU64,
}

/// Concurrent `Manifest`/`Get` requests served at once; the rest wait.
pub const MAX_CONCURRENT: usize = 4;
/// How long a scan result answers further requests. A stale answer is safe: `Get` re-checks size and hash.
pub const SCAN_TTL: Duration = Duration::from_secs(3);

impl Local {
    pub fn new(root: PathBuf, state: SyncState, limits: Limits, vault_id: String, addrs: Vec<String>, scan_ttl: Duration) -> Local {
        Local { root, state, limits, vault_id, addrs, permits: Semaphore::new(MAX_CONCURRENT), scan_ttl, scanned: Mutex::new(None), scan_gen: AtomicU64::new(0) }
    }

    /// Drops the cached scan: a local edit was seen, and the peer we are about to notify must not be answered from before it.
    pub fn forget_scan(&self) {
        self.scan_gen.fetch_add(1, Ordering::SeqCst);
        *self.scanned.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    Hello,
    Manifest,
    File,
    Changed,
    PullNow,
    Claim,
    Refused,
}

/// The single entry point for a host's accept loop: a peer that opens a stream and goes quiet frees the task.
pub async fn read_request_timed<R: AsyncRead + Unpin>(r: &mut R) -> Result<Request, WireError> {
    tokio::time::timeout(REQUEST_TIMEOUT, read_request(r)).await.map_err(|_| WireError::Timeout)?
}

async fn refuse<S: AsyncWrite + Unpin>(stream: &mut S, why: &str) -> Result<Served, WireError> {
    write_response(stream, &Response::Refused(why.to_string())).await?;
    Ok(Served::Refused)
}

/// The vault's manifest: the last scan if it is younger than the TTL, else a new scan (off the async threads).
/// `None` when the vault cannot be scanned.
async fn scan_now(local: &Local) -> Option<Manifest> {
    let (root, dir, limits) = (local.root.clone(), local.state.dir.clone(), local.limits.clone());
    scan_with(local, move || local_manifest(&root, &SyncState { dir }, &limits).ok().map(|r| r.manifest)).await
}

async fn scan_with(local: &Local, scan: impl FnOnce() -> Option<Manifest> + Send + 'static) -> Option<Manifest> {
    if let Some((at, m)) = local.scanned.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < local.scan_ttl {
            return Some(m.clone());
        }
    }
    let started = local.scan_gen.load(Ordering::SeqCst);
    let fresh = tokio::task::spawn_blocking(scan).await.ok().flatten()?;
    let mut cache = local.scanned.lock().unwrap_or_else(|e| e.into_inner());
    if local.scan_gen.load(Ordering::SeqCst) == started {
        *cache = Some((Instant::now(), fresh.clone()));
    }
    Some(fresh)
}

fn group_state(group: &Mutex<GroupState>) -> GroupState {
    group.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Answers one request. `peer` is the authenticated key of the other device; callers have already checked it is a member.
pub async fn serve_request<S>(
    local: &Local,
    group: &Mutex<GroupState>,
    me: &str,
    peer: &str,
    req: Request,
    stream: &mut S,
) -> Result<Served, WireError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let mut guard = StallGuard::new(stream);
    let stream = &mut guard;
    match req {
        Request::Hello { proto, .. } => {
            if proto != PROTO {
                return refuse(stream, "proto").await;
            }
            let g = group_state(group);
            let resp = Response::Hello { proto: PROTO, vault_id: local.vault_id.clone(), epoch: g.epoch, active: g.active, addrs: local.addrs.clone() };
            write_response(stream, &resp).await?;
            Ok(Served::Hello)
        }
        Request::Manifest => {
            let _permit = local.permits.acquire().await;
            let Some(manifest) = scan_now(local).await else { return refuse(stream, "vault").await };
            match write_response(stream, &Response::Manifest(manifest)).await {
                Err(WireError::TooLarge) => refuse(stream, "too-large").await,
                other => other.map(|_| Served::Manifest),
            }
        }
        Request::Get { path, hash } => {
            if is_excluded(&path) {
                return refuse(stream, "gone").await;
            }
            let _permit = local.permits.acquire().await;
            let Some(manifest) = scan_now(local).await else { return refuse(stream, "vault").await };
            let Some(entry) = manifest.entries.get(&path).filter(|e| e.hash == hash).cloned() else {
                return refuse(stream, "gone").await;
            };
            let root = local.root.clone();
            let opened = {
                let (path, entry) = (path.clone(), entry.clone());
                tokio::task::spawn_blocking(move || open_verified(&root, &path, &entry)).await.ok().flatten()
            };
            let Some(file) = opened else { return refuse(stream, "gone").await };
            write_response(stream, &Response::File { size: entry.size }).await?;
            send_body(stream, file, entry.size).await?;
            Ok(Served::File)
        }
        Request::Changed => {
            write_response(stream, &Response::Ok).await?;
            Ok(Served::Changed)
        }
        Request::PullNow => {
            write_response(stream, &Response::Ok).await?;
            Ok(Served::PullNow)
        }
        Request::Claim { epoch } => {
            let reply = {
                let mut g = group.lock().unwrap_or_else(|e| e.into_inner());
                let reply = on_claim(&mut g, peer, epoch, me);
                if reply == ClaimReply::Accepted {
                    // Losing this write only means the next claim settles it again.
                    let _ = g.save(&local.state.dir);
                }
                match reply {
                    ClaimReply::Accepted => Response::ClaimAck { epoch: g.epoch, active: g.active.clone() },
                    ClaimReply::Newer { epoch, active } => Response::ClaimAck { epoch, active },
                }
            };
            write_response(stream, &reply).await?;
            Ok(Served::Claim)
        }
    }
}

/// Opens the file only when it is a regular file, reached without a symlink, whose bytes are exactly the manifest's.
/// Hashing the open handle means a path swapped after the manifest scan cannot make other bytes leave the vault.
fn open_verified(root: &Path, p: &RelPath, want: &Entry) -> Option<std::fs::File> {
    let abs = resolve_in(root, p).ok()?;
    let mut f = open_nofollow(&abs).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() || meta.len() != want.size {
        return None;
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hex != want.hash {
        return None;
    }
    f.seek(SeekFrom::Start(0)).ok()?;
    Some(f)
}

/// Sends exactly `size` bytes; a file that turned out shorter ends the stream early so the peer rejects it.
async fn send_body<S: AsyncWrite + Unpin>(stream: &mut S, mut file: std::fs::File, size: u64) -> Result<(), WireError> {
    let mut remaining = size;
    while remaining > 0 {
        let want = remaining.min(CHUNK as u64) as usize;
        let (f, buf) = tokio::task::spawn_blocking(move || {
            let mut buf = vec![0u8; want];
            let n = file.read(&mut buf)?;
            buf.truncate(n);
            std::io::Result::Ok((file, buf))
        })
        .await
        .map_err(|e| WireError::Io(std::io::Error::other(e)))?
        .map_err(WireError::Io)?;
        if buf.is_empty() {
            return Err(WireError::Short);
        }
        stream.write_all(&buf).await.map_err(WireError::Io)?;
        remaining -= buf.len() as u64;
        file = f;
    }
    stream.flush().await.map_err(WireError::Io)
}

pub trait OpenStream {
    type S: AsyncRead + AsyncWrite + Unpin + Send;
    fn open(&mut self) -> impl Future<Output = Result<Self::S, TransportError>> + Send;
}

fn te(e: WireError) -> TransportError {
    TransportError(e.to_string())
}

fn refused(why: &str) -> TransportError {
    TransportError(format!("peer refused: {why}"))
}

fn unexpected() -> TransportError {
    TransportError("peer sent an unexpected response".into())
}

/// One request on its own stream; the stream is returned for any body that follows.
async fn exchange<O: OpenStream>(o: &mut O, req: &Request) -> Result<(Response, O::S), TransportError> {
    let mut s = o.open().await?;
    let resp = tokio::time::timeout(RESPONSE_TIMEOUT, async {
        write_request(&mut s, req).await?;
        read_response(&mut s).await
    })
    .await
    .map_err(|_| te(WireError::Timeout))?
    .map_err(te)?;
    Ok((resp, s))
}

pub struct StreamTransport<O: OpenStream> {
    opener: O,
    max_file_bytes: u64,
}

impl<O: OpenStream> StreamTransport<O> {
    pub fn new(opener: O, limits: &Limits) -> Self {
        StreamTransport { opener, max_file_bytes: limits.max_file_bytes }
    }
}

impl<O: OpenStream + Send> SyncTransport for StreamTransport<O> {
    async fn remote_manifest(&mut self) -> Result<Manifest, TransportError> {
        match exchange(&mut self.opener, &Request::Manifest).await?.0 {
            Response::Manifest(m) => Ok(m),
            Response::Refused(why) => Err(refused(&why)),
            _ => Err(unexpected()),
        }
    }

    async fn fetch(&mut self, p: &RelPath, hash: &str) -> Result<Vec<u8>, TransportError> {
        let (resp, mut s) = exchange(&mut self.opener, &Request::Get { path: p.clone(), hash: hash.to_string() }).await?;
        match resp {
            Response::File { size } => read_file_body(&mut s, size, self.max_file_bytes, IDLE_TIMEOUT).await.map_err(te),
            Response::Refused(why) => Err(refused(&why)),
            _ => Err(unexpected()),
        }
    }
}

/// Returns the peer's answer as is, including `Refused("proto")`: the caller decides what a refusal means.
pub async fn hello<O: OpenStream>(o: &mut O, mine: Request) -> Result<Response, TransportError> {
    Ok(exchange(o, &mine).await?.0)
}

pub async fn send_changed<O: OpenStream>(o: &mut O) -> Result<(), TransportError> {
    send_notice(o, &Request::Changed).await
}

pub async fn send_pull_now<O: OpenStream>(o: &mut O) -> Result<(), TransportError> {
    send_notice(o, &Request::PullNow).await
}

async fn send_notice<O: OpenStream>(o: &mut O, req: &Request) -> Result<(), TransportError> {
    match exchange(o, req).await?.0 {
        Response::Ok => Ok(()),
        Response::Refused(why) => Err(refused(&why)),
        _ => Err(unexpected()),
    }
}

/// `Accepted` when the peer's answer names `me` as the active device at `epoch`.
pub async fn send_claim<O: OpenStream>(o: &mut O, epoch: u64, me: &str) -> Result<ClaimReply, TransportError> {
    match exchange(o, &Request::Claim { epoch }).await?.0 {
        Response::ClaimAck { epoch: e, active } if e == epoch && active == me => Ok(ClaimReply::Accepted),
        Response::ClaimAck { epoch, active } => Ok(ClaimReply::Newer { epoch, active }),
        Response::Refused(why) => Err(refused(&why)),
        _ => Err(unexpected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault_sync::engine::{sync_round, SyncError};
    use crate::vault_sync::group::GroupState;
    use crate::vault_sync::manifest::sha256_hex;
    use crate::vault_sync::wire::{read_file_body, read_response, write_request, write_response, PROTO};
    use chrono::{TimeZone, Utc};
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use tokio::io::{duplex, DuplexStream};

    const KEY_A: &str = "aa";
    const KEY_B: &str = "bb";

    fn rp(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 19, 9, 5, 0).unwrap()
    }

    /// A vault and its state folder, side by side in a temp dir.
    fn side(dir: &Path, name: &str) -> Arc<Local> {
        let root = dir.join(name);
        fs::create_dir_all(root.join(".obsidian")).unwrap();
        side_with_ttl(dir, name, Duration::ZERO)
    }

    fn side_with_ttl(dir: &Path, name: &str, ttl: Duration) -> Arc<Local> {
        let root = dir.join(name);
        fs::create_dir_all(root.join(".obsidian")).unwrap();
        Arc::new(Local::new(
            root,
            SyncState { dir: dir.join(format!("{name}-state")) },
            Limits::default(),
            format!("vault-{name}"),
            vec!["127.0.0.1:1".into()],
            ttl,
        ))
    }

    fn put(l: &Local, rel: &str, bytes: &[u8]) {
        let p = l.root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }

    fn files(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, rel: &str, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for e in fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                if e.path().is_dir() {
                    walk(&e.path(), &r, out);
                } else {
                    out.insert(r, fs::read(e.path()).unwrap());
                }
            }
        }
        let mut out = Default::default();
        walk(root, "", &mut out);
        out
    }

    /// Serves one request per stream from `local`, as the host's accept loop does.
    #[derive(Clone)]
    struct Opener {
        local: Arc<Local>,
        group: Arc<Mutex<GroupState>>,
        me: String,
        peer: String,
        /// For this path, announce the file and then drop the stream after half the bytes.
        cut: Option<String>,
        /// With `cut`: keep the stream open and silent instead of dropping it.
        hang: bool,
    }

    impl Opener {
        fn new(local: &Arc<Local>, me: &str, peer: &str) -> Opener {
            Opener { local: local.clone(), group: Arc::new(Mutex::new(GroupState::default())), me: me.into(), peer: peer.into(), cut: None, hang: false }
        }
    }

    impl OpenStream for Opener {
        type S = DuplexStream;
        async fn open(&mut self) -> Result<DuplexStream, TransportError> {
            let (client, mut server) = duplex(1 << 16);
            let me = self.clone();
            tokio::spawn(async move {
                let Ok(req) = read_request_timed(&mut server).await else { return };
                if let (Some(cut), Request::Get { path, .. }) = (&me.cut, &req) {
                    if path.as_str() == cut {
                        let bytes = fs::read(me.local.root.join(path.as_str())).unwrap();
                        write_response(&mut server, &Response::File { size: bytes.len() as u64 }).await.unwrap();
                        tokio::io::AsyncWriteExt::write_all(&mut server, &bytes[..bytes.len() / 2]).await.unwrap();
                        if me.hang {
                            std::future::pending::<()>().await;
                        }
                        return;
                    }
                }
                let _ = serve_request(&me.local, &me.group, &me.me, &me.peer, req, &mut server).await;
            });
            Ok(client)
        }
    }

    /// Sends one raw request and returns the response, any file body and what the server says it did.
    async fn ask(local: &Arc<Local>, group: &Arc<Mutex<GroupState>>, req: Request) -> (Response, Vec<u8>, Served) {
        let (mut client, mut server) = duplex(1 << 16);
        let (l, g) = (local.clone(), group.clone());
        let task = tokio::spawn(async move {
            let req = read_request_timed(&mut server).await.unwrap();
            serve_request(&l, &g, KEY_A, KEY_B, req, &mut server).await.unwrap()
        });
        write_request(&mut client, &req).await.unwrap();
        let resp = read_response(&mut client).await.unwrap();
        let body = match &resp {
            Response::File { size } => read_file_body(&mut client, *size, u64::MAX, IDLE_TIMEOUT).await.unwrap(),
            _ => Vec::new(),
        };
        (resp, body, task.await.unwrap())
    }

    fn fresh_group() -> Arc<Mutex<GroupState>> {
        Arc::new(Mutex::new(GroupState::default()))
    }

    async fn round(me: &Arc<Local>, other: &Arc<Local>, resolver: bool) -> Result<crate::vault_sync::Report, SyncError> {
        let mut t = StreamTransport::new(Opener::new(other, KEY_B, KEY_A), &me.limits);
        sync_round(&me.root, &me.state, "peer1", "other", resolver, &mut t, &me.limits, None, now()).await
    }

    async fn converge(a: &Arc<Local>, b: &Arc<Local>) {
        for _ in 0..8 {
            let ra = round(a, b, true).await.unwrap();
            let rb = round(b, a, false).await.unwrap();
            let zero = |r: &crate::vault_sync::Report| r.taken + r.deleted + r.merged + r.retried == 0 && r.conflicts.is_empty();
            if zero(&ra) && zero(&rb) {
                return;
            }
        }
        panic!("did not converge");
    }

    #[tokio::test]
    async fn full_round_over_streams_converges() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (side(dir.path(), "a"), side(dir.path(), "b"));
        put(&a, "n/one.md", b"v1\n");
        put(&a, "pic.png", &[1, 2, 3]);
        put(&b, "from-b.md", b"hello from b\n");
        converge(&a, &b).await;
        assert_eq!(files(&a.root), files(&b.root));
        assert_eq!(files(&a.root).len(), 3);

        put(&a, "n/one.md", b"v2 longer\n");
        put(&b, "from-b.md", b"edited on b\n");
        converge(&a, &b).await;
        assert_eq!(fs::read(b.root.join("n/one.md")).unwrap(), b"v2 longer\n");
        assert_eq!(fs::read(a.root.join("from-b.md")).unwrap(), b"edited on b\n");

        fs::remove_file(a.root.join("n/one.md")).unwrap();
        fs::remove_file(b.root.join("from-b.md")).unwrap();
        converge(&a, &b).await;
        assert!(!b.root.join("n/one.md").exists() && !a.root.join("from-b.md").exists());
        assert_eq!(files(&a.root), files(&b.root));
    }

    #[tokio::test]
    async fn get_refuses_path_not_in_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let a = side(dir.path(), "a");
        put(&a, "real.md", b"real");
        let secret = dir.path().join("secret.txt");
        fs::write(&secret, b"outside the vault").unwrap();
        let g = fresh_group();
        for (path, hash) in [
            ("ghost.md", sha256_hex(b"real")),
            ("real.md", sha256_hex(b"something else")),
            ("../secret.txt", sha256_hex(b"outside the vault")),
        ] {
            let Ok(path) = RelPath::parse(path) else { continue };
            let (resp, body, served) = ask(&a, &g, Request::Get { path, hash }).await;
            assert_eq!(resp, Response::Refused("gone".into()));
            assert!(body.is_empty());
            assert_eq!(served, Served::Refused);
        }
        let (resp, body, served) = ask(&a, &g, Request::Get { path: rp("real.md"), hash: sha256_hex(b"real") }).await;
        assert_eq!((resp, body, served), (Response::File { size: 4 }, b"real".to_vec(), Served::File));
    }

    #[tokio::test]
    async fn get_refuses_excluded_and_dotfiles() {
        let dir = tempfile::tempdir().unwrap();
        let a = side(dir.path(), "a");
        let hidden = [".obsidian/app.json", ".hidden.md", "d/.DS_Store", ".muya-sync-ab12.tmp", ".trash/old.md"];
        for h in hidden {
            put(&a, h, b"private");
        }
        put(&a, "ok.md", b"private");
        let g = fresh_group();
        for h in hidden {
            let (resp, body, _) = ask(&a, &g, Request::Get { path: rp(h), hash: sha256_hex(b"private") }).await;
            assert_eq!(resp, Response::Refused("gone".into()), "{h}");
            assert!(body.is_empty(), "{h}");
        }
        // Same bytes, same hash, a normal name: served. The refusals above are about the name.
        let (resp, body, _) = ask(&a, &g, Request::Get { path: rp("ok.md"), hash: sha256_hex(b"private") }).await;
        assert_eq!((resp, body), (Response::File { size: 7 }, b"private".to_vec()));
    }

    #[tokio::test]
    async fn get_refuses_stale_hash() {
        let dir = tempfile::tempdir().unwrap();
        let a = side(dir.path(), "a");
        put(&a, "n.md", b"old text");
        let old = sha256_hex(b"old text");
        let g = fresh_group();
        assert!(matches!(ask(&a, &g, Request::Get { path: rp("n.md"), hash: old.clone() }).await.0, Response::File { .. }));
        put(&a, "n.md", b"new text, edited after the manifest was sent");
        let (resp, body, _) = ask(&a, &g, Request::Get { path: rp("n.md"), hash: old }).await;
        assert_eq!(resp, Response::Refused("gone".into()));
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn get_never_follows_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let a = side(dir.path(), "a");
        put(&a, "n.md", b"inside");
        put(&a, "d/x.md", b"inside too");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.md"), b"TOP SECRET OUTSIDE THE VAULT").unwrap();
        fs::write(outside.join("x.md"), b"TOP SECRET DIRECTORY CONTENT").unwrap();
        let g = fresh_group();
        let (honest, ..) = ask(&a, &g, Request::Manifest).await;
        let Response::Manifest(m) = honest else { panic!("manifest expected") };
        let (n_hash, x_hash) = (m.entries[&rp("n.md")].hash.clone(), m.entries[&rp("d/x.md")].hash.clone());

        // After the manifest went out, the file and a directory are swapped for symlinks to outside the vault.
        fs::remove_file(a.root.join("n.md")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.md"), a.root.join("n.md")).unwrap();
        fs::remove_dir_all(a.root.join("d")).unwrap();
        std::os::unix::fs::symlink(&outside, a.root.join("d")).unwrap();

        let attempts = [
            ("n.md", n_hash),
            ("n.md", sha256_hex(b"TOP SECRET OUTSIDE THE VAULT")),
            ("d/x.md", x_hash),
            ("d/x.md", sha256_hex(b"TOP SECRET DIRECTORY CONTENT")),
        ];
        for (path, hash) in attempts {
            let (resp, body, served) = ask(&a, &g, Request::Get { path: rp(path), hash }).await;
            assert_eq!(resp, Response::Refused("gone".into()), "{path}");
            assert!(body.is_empty() && served == Served::Refused, "{path}");
        }
    }

    #[test]
    fn open_verified_refuses_symlink_leaf_and_parent_on_its_own() {
        // The manifest check is a first layer; this is the second, tested without it.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.md"), b"secret").unwrap();
        fs::write(root.join("real.md"), b"real").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.md"), root.join("leaf.md")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("dirlink")).unwrap();
        let want = |b: &[u8]| Entry { hash: sha256_hex(b), size: b.len() as u64, mtime_ms: 0, supersedes: vec![] };
        assert!(open_verified(&root, &rp("real.md"), &want(b"real")).is_some());
        assert!(open_verified(&root, &rp("leaf.md"), &want(b"secret")).is_none(), "symlink leaf");
        assert!(open_verified(&root, &rp("dirlink/secret.md"), &want(b"secret")).is_none(), "symlink parent");
        assert!(open_verified(&root, &rp("real.md"), &want(b"other")).is_none(), "content differs from the manifest");
        assert!(open_verified(&root, &rp("real.md"), &Entry { size: 99, ..want(b"real") }).is_none(), "size differs");
    }

    #[tokio::test]
    async fn dropped_stream_mid_file_fails_only_that_path() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (side(dir.path(), "a"), side(dir.path(), "b"));
        put(&b, "big.md", &b"line of text\n".repeat(500));
        put(&b, "small.md", b"small\n");
        let mut opener = Opener::new(&b, KEY_B, KEY_A);
        opener.cut = Some("big.md".into());
        let mut t = StreamTransport::new(opener, &a.limits);
        let report = sync_round(&a.root, &a.state, "peer1", "b", true, &mut t, &a.limits, None, now()).await.expect("the round goes on");
        assert_eq!(report.taken, 1);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, rp("big.md"));
        assert!(a.root.join("small.md").exists());
        assert!(!a.root.join("big.md").exists(), "short content is never applied");
        // The next round, with a healthy stream, finishes the job.
        round(&a, &b, true).await.unwrap();
        assert_eq!(fs::read(a.root.join("big.md")).unwrap(), b"line of text\n".repeat(500));
    }

    #[tokio::test]
    async fn proto_mismatch_refused() {
        let dir = tempfile::tempdir().unwrap();
        let a = side(dir.path(), "a");
        let mut o = Opener::new(&a, KEY_A, KEY_B);
        let mine = |proto| Request::Hello { proto, vault_id: "theirs".into(), epoch: 0, active: String::new(), addrs: vec![] };
        assert_eq!(hello(&mut o, mine(PROTO + 1)).await.unwrap(), Response::Refused("proto".into()));
        match hello(&mut o, mine(PROTO)).await.unwrap() {
            Response::Hello { proto, vault_id, epoch, active, addrs } => {
                assert_eq!((proto, vault_id.as_str(), epoch, active.as_str()), (PROTO, "vault-a", 0, ""));
                assert_eq!(addrs, ["127.0.0.1:1"]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn claim_over_stream_updates_group() {
        let dir = tempfile::tempdir().unwrap();
        let a = side(dir.path(), "a");
        let mut o = Opener::new(&a, KEY_A, KEY_B);
        *o.group.lock().unwrap() = GroupState { epoch: 3, active: "cc".into(), confirmed: false };
        assert_eq!(send_claim(&mut o, 4, KEY_B).await.unwrap(), ClaimReply::Accepted);
        assert_eq!(*o.group.lock().unwrap(), GroupState { epoch: 4, active: KEY_B.into(), confirmed: false });
        assert_eq!(GroupState::load(&a.state.dir).active, KEY_B, "the new state is on disk");
        // A claim for the same epoch from a higher key than the active one is answered with the current state.
        let mut o2 = o.clone();
        o2.peer = "dd".into();
        assert_eq!(send_claim(&mut o2, 4, "dd").await.unwrap(), ClaimReply::Newer { epoch: 4, active: KEY_B.into() });
        send_changed(&mut o).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_file_body_times_out_and_fails_only_that_path() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (side(dir.path(), "a"), side(dir.path(), "b"));
        put(&b, "big.md", &b"line of text\n".repeat(500));
        put(&b, "small.md", b"small\n");
        let mut opener = Opener::new(&b, KEY_B, KEY_A);
        opener.cut = Some("big.md".into());
        opener.hang = true;
        let mut t = StreamTransport::new(opener, &a.limits);
        let started = tokio::time::Instant::now();
        let round = sync_round(&a.root, &a.state, "peer1", "b", true, &mut t, &a.limits, None, now());
        let report = tokio::time::timeout(Duration::from_secs(3600), round).await.expect("a silent peer must not hold the round forever").expect("the round goes on");
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, rp("big.md"));
        assert!(report.failed[0].1.contains("stopped sending"), "{:?}", report.failed[0]);
        assert_eq!(report.taken, 1);
        assert!(started.elapsed() >= IDLE_TIMEOUT && started.elapsed() < IDLE_TIMEOUT * 2);
        assert!(!a.root.join("big.md").exists());
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_request_times_out() {
        let (_client, mut server) = duplex(1 << 12);
        let started = tokio::time::Instant::now();
        let out = tokio::time::timeout(Duration::from_secs(3600), read_request_timed(&mut server)).await.expect("no request timeout");
        assert!(matches!(out, Err(WireError::Timeout)), "{out:?}");
        assert_eq!(started.elapsed(), REQUEST_TIMEOUT);
        // A frame that starts and then stalls is cut off the same way.
        let (mut c2, mut s2) = duplex(1 << 12);
        c2.write_all(&100u32.to_be_bytes()).await.unwrap();
        c2.write_all(b"{\"t\":").await.unwrap();
        let out = tokio::time::timeout(Duration::from_secs(3600), read_request_timed(&mut s2)).await.expect("no request timeout");
        assert!(matches!(out, Err(WireError::Timeout)), "{out:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_that_never_reads_gives_its_permit_back() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::ZERO);
        let big = vec![b'x'; 2 << 20];
        put(&a, "big.md", &big);
        let g = fresh_group();
        let mut stalled = Vec::new();
        let mut keep = Vec::new();
        for _ in 0..MAX_CONCURRENT {
            let (mut client, mut server) = duplex(4096);
            write_request(&mut client, &Request::Get { path: rp("big.md"), hash: sha256_hex(&big) }).await.unwrap();
            let (l, g) = (a.clone(), g.clone());
            stalled.push(tokio::spawn(async move {
                let req = read_request_timed(&mut server).await.unwrap();
                serve_request(&l, &g, KEY_A, KEY_B, req, &mut server).await
            }));
            keep.push(client); // open, but nobody reads
        }
        while a.permits.available_permits() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let other = tokio::spawn({
            let (a, g) = (a.clone(), g.clone());
            async move { ask(&a, &g, Request::Manifest).await.0 }
        });
        let resp = tokio::time::timeout(IDLE_TIMEOUT * 3, other).await.expect("a stalled peer must not hold the pool").unwrap();
        assert!(matches!(resp, Response::Manifest(_)));
        for t in stalled {
            assert!(t.await.unwrap().is_err(), "the stalled stream is aborted");
        }
        assert_eq!(a.permits.available_permits(), MAX_CONCURRENT);
        drop(keep);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_reader_that_keeps_reading_is_served_past_the_idle_limit() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::ZERO);
        let big = vec![b'y'; 2 << 20];
        put(&a, "big.md", &big);
        let (mut client, mut server) = duplex(4096);
        write_request(&mut client, &Request::Get { path: rp("big.md"), hash: sha256_hex(&big) }).await.unwrap();
        let (l, g) = (a.clone(), fresh_group());
        let task = tokio::spawn(async move {
            let req = read_request_timed(&mut server).await.unwrap();
            serve_request(&l, &g, KEY_A, KEY_B, req, &mut server).await
        });
        let Response::File { size } = read_response(&mut client).await.unwrap() else { panic!("no file") };
        let started = tokio::time::Instant::now();
        let mut got = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        while got < size {
            tokio::time::sleep(Duration::from_secs(2)).await;
            got += tokio::io::AsyncReadExt::read(&mut client, &mut buf).await.unwrap() as u64;
        }
        assert!(started.elapsed() > IDLE_TIMEOUT, "the transfer must outlast the idle limit to prove the point");
        assert_eq!(task.await.unwrap().unwrap(), Served::File);
    }

    #[tokio::test]
    async fn manifest_is_cached_within_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::from_millis(1000));
        put(&a, "first.md", b"1");
        let g = fresh_group();
        let names = |r: Response| match r {
            Response::Manifest(m) => m.entries.keys().map(|k| k.to_string()).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(names(ask(&a, &g, Request::Manifest).await.0), ["first.md"]);
        put(&a, "second.md", b"2");
        assert_eq!(names(ask(&a, &g, Request::Manifest).await.0), ["first.md"], "within the TTL the earlier scan answers");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(names(ask(&a, &g, Request::Manifest).await.0), ["first.md", "second.md"]);
    }

    #[tokio::test]
    async fn a_forgotten_scan_shows_the_new_file_within_the_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::from_secs(60));
        put(&a, "first.md", b"1");
        let g = fresh_group();
        let count = |r: Response| match r {
            Response::Manifest(m) => m.entries.len(),
            other => panic!("{other:?}"),
        };
        assert_eq!(count(ask(&a, &g, Request::Manifest).await.0), 1);
        put(&a, "second.md", b"2");
        a.forget_scan();
        assert_eq!(count(ask(&a, &g, Request::Manifest).await.0), 2);
    }

    #[tokio::test]
    async fn a_scan_in_flight_when_the_scan_is_forgotten_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::from_secs(60));
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let held = a.clone();
        let old = tokio::spawn(async move {
            scan_with(&held, move || {
                started_tx.send(()).unwrap();
                go_rx.recv().unwrap();
                Some(Manifest::default())
            })
            .await
        });
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap()).await.unwrap();
        put(&a, "after.md", b"1");
        a.forget_scan();
        go_tx.send(()).unwrap();
        old.await.unwrap();
        let g = fresh_group();
        match ask(&a, &g, Request::Manifest).await.0 {
            Response::Manifest(m) => assert_eq!(m.entries.len(), 1, "the pre-edit scan must not have been cached"),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn get_after_file_changed_within_ttl_is_refused_not_stale() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::from_secs(60));
        put(&a, "n.md", b"old text");
        let old = sha256_hex(b"old text");
        let g = fresh_group();
        assert!(matches!(ask(&a, &g, Request::Manifest).await.0, Response::Manifest(_)));
        put(&a, "n.md", b"new, and a different length");
        let (resp, body, _) = ask(&a, &g, Request::Get { path: rp("n.md"), hash: old }).await;
        assert_eq!(resp, Response::Refused("gone".into()));
        assert!(body.is_empty(), "no byte of the changed file goes out under the old hash");
    }

    #[tokio::test]
    async fn get_refuses_same_size_different_content_within_ttl() {
        // Same length, so only the content hash of the open file tells the versions apart.
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::from_secs(60));
        put(&a, "n.md", b"AAAA AAAA");
        let g = fresh_group();
        assert!(matches!(ask(&a, &g, Request::Manifest).await.0, Response::Manifest(_)));
        put(&a, "n.md", b"BBBB BBBB");
        let (resp, body, _) = ask(&a, &g, Request::Get { path: rp("n.md"), hash: sha256_hex(b"AAAA AAAA") }).await;
        assert_eq!(resp, Response::Refused("gone".into()));
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn concurrent_gets_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let a = side_with_ttl(dir.path(), "a", Duration::ZERO);
        put(&a, "n.md", b"hello");
        let g = fresh_group();
        // With every permit held, a request waits instead of scanning.
        let held = a.permits.acquire_many(MAX_CONCURRENT as u32).await.unwrap();
        let waiting = tokio::spawn({
            let (a, g) = (a.clone(), g.clone());
            async move { ask(&a, &g, Request::Get { path: rp("n.md"), hash: sha256_hex(b"hello") }).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!waiting.is_finished(), "a request must wait for a permit");
        drop(held);
        let (resp, body, _) = tokio::time::timeout(Duration::from_secs(10), waiting).await.expect("completes once a permit is free").unwrap();
        assert_eq!((resp, body), (Response::File { size: 5 }, b"hello".to_vec()));
        // Many more requests than permits all complete.
        let all: Vec<_> = (0..4 * MAX_CONCURRENT)
            .map(|_| {
                let (a, g) = (a.clone(), g.clone());
                tokio::spawn(async move { ask(&a, &g, Request::Get { path: rp("n.md"), hash: sha256_hex(b"hello") }).await.1 })
            })
            .collect();
        for t in all {
            assert_eq!(tokio::time::timeout(Duration::from_secs(10), t).await.unwrap().unwrap(), b"hello");
        }
        assert_eq!(a.permits.available_permits(), MAX_CONCURRENT, "every permit is returned");
    }
}
