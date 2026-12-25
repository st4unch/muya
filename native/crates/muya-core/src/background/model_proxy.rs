//! The model proxy (docs/prd-agent-model-providers.md §7.3): Pi reaches a custom model only through this Unix socket,
//! which answers only the process bound to a grant, named by the kernel. It knows grants, not agents or roles.

use super::lineage;
use crate::gateway::downstream::remote::{custom_header, denied, private_address, vet_addresses};
use gateway_http::header::{HeaderMap, HeaderName, HeaderValue};
use gateway_http::Url;
use http_body_util::{BodyExt, Either, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::collections::HashMap;
use std::future::Future;
use std::io::{Error, ErrorKind};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const SOCKET: &str = "model.sock";
/// Also the most that waits for Pi per request on this side: the provider is read no faster.
const MAX_BUFFER: usize = 64 << 10;
const MAX_ERROR_BODY: usize = 64 << 10;
const MAX_HEADER_VALUE: usize = 8 << 10;
pub(super) const REMOVED: &[u8] = b"[removed]";
const UNAVAILABLE: &str = "Muya could not open its model connection.";
// Per process, so that one caller never takes the connections of the other runs.
const PER_PROCESS: usize = 6;
const PER_ENDED_PROCESS: usize = 2;
const PASSED_ON: [&str; 7] = ["content-type", "accept", "user-agent", "anthropic-version", "anthropic-beta", "idempotency-key", "x-client-request-id"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Completions,
    Responses,
    Messages,
}

impl Api {
    /// The one path a provider of this format is asked for.
    fn path(self) -> &'static str {
        match self {
            Self::Completions => "/chat/completions",
            Self::Responses => "/responses",
            Self::Messages => "/v1/messages",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    Bearer,
    XApiKey,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Follows the shell's HTTP proxy, as the CLIs do.
    Auto,
    Direct,
}

/// The HTTP proxy settings of the login shell. No `Debug`: a proxy address can hold a password.
#[derive(Clone, Default)]
pub struct ShellProxy {
    pub https: Option<String>,
    pub all: Option<String>,
    pub no_proxy: Option<String>,
}

impl ShellProxy {
    pub fn from_env(env: &HashMap<String, String>) -> Self {
        // The lower-case name counts, as for the CLIs.
        let of = |name: &str| env.get(&name.to_ascii_lowercase()).or_else(|| env.get(name)).filter(|v| !v.trim().is_empty()).cloned();
        Self { https: of("HTTPS_PROXY"), all: of("ALL_PROXY"), no_proxy: of("NO_PROXY") }
    }
}

/// Everything one run's requests need: where they go and what goes with them. No `Debug`: it holds the key.
#[derive(Clone)]
pub struct Target {
    /// `muya-…`, the name in Pi's requests.
    pub provider: String,
    /// For the sentences Pi shows.
    pub name: String,
    pub api: Api,
    pub base_url: String,
    pub auth: Auth,
    pub key: Option<Zeroizing<String>>,
    /// The provider's own headers, name and value.
    pub headers: Vec<(String, Zeroizing<String>)>,
    pub models: Vec<String>,
    pub network: Network,
    /// The operator's tick "Send the key without encryption".
    pub plain_http: bool,
    pub shell_proxy: ShellProxy,
}

/// Why a grant ended; the process that had it is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The operator locked the Password Store, or ended all model access.
    Locked,
    SwitchedOff,
    Over,
}

/// What `testStatus` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub grants: usize,
    /// Grants that hold a key or header value in memory.
    pub held_keys: usize,
}

/// Which names a provider's own header may have, and which values.
pub fn header_allowed(name: &str, value: &str) -> bool {
    let Ok(parsed) = custom_header(name) else { return false };
    let name = parsed.as_str();
    !(matches!(name, "cookie" | "x-api-key" | "forwarded") || name.starts_with("x-forwarded-"))
        && value.len() <= MAX_HEADER_VALUE
        && !value.contains(['\r', '\n', '\0'])
        && HeaderValue::from_str(value).is_ok()
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub header: Duration,
    pub body: Duration,
    pub connect: Duration,
    pub first_byte: Duration,
    pub idle: Duration,
    pub request: Duration,
    /// One check of the provider test.
    pub check: Duration,
    pub max_body: usize,
    /// Request bodies of all runs together.
    pub max_bodies: usize,
    pub max_answer: u64,
    pub per_run: usize,
    pub total: usize,
    pub connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        let s = Duration::from_secs;
        Self {
            header: s(10),
            body: s(60),
            connect: s(10),
            first_byte: s(285),
            idle: s(285),
            request: s(3600),
            check: s(60),
            max_body: 32 << 20,
            max_bodies: 256 << 20,
            max_answer: 64 << 20,
            per_run: 4,
            total: 24,
            connections: 32,
        }
    }
}

/// Test seams (§5): never in a release build.
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Default)]
pub struct Seams {
    pub limits: Limits,
    /// `{"host": ["address", …]}`, read at each lookup; each lookup adds the host to `<path>.log`.
    pub dns: Option<PathBuf>,
    /// A PEM file of one more certificate authority.
    pub ca: Option<PathBuf>,
}

#[cfg(feature = "test-hooks")]
impl Seams {
    pub fn from_env() -> Self {
        let path = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let mut limits = Limits::default();
        limits.set(&std::env::var("MUYA_TEST_MODEL_LIMITS").unwrap_or_default());
        Self { limits, dns: path("MUYA_TEST_MODEL_DNS"), ca: path("MUYA_TEST_MODEL_CA") }
    }
}

#[cfg(feature = "test-hooks")]
impl Limits {
    /// `first_byte_ms=1000,idle_ms=1000`; other names, such as the manager's, are left alone.
    pub fn set(&mut self, text: &str) {
        for (name, value) in text.split(',').filter_map(|p| p.trim().split_once('=')) {
            let Ok(n) = value.parse::<u64>() else { continue };
            let ms = Duration::from_millis(n);
            match name {
                "header_ms" => self.header = ms,
                "body_ms" => self.body = ms,
                "connect_ms" => self.connect = ms,
                "first_byte_ms" => self.first_byte = ms,
                "idle_ms" => self.idle = ms,
                "request_ms" => self.request = ms,
                "check_ms" => self.check = ms,
                "max_bodies" => self.max_bodies = n as usize,
                "max_answer" => self.max_answer = n,
                _ => {}
            }
        }
    }
}

struct Live {
    /// Without key and header values: those are in `secrets`. Here the header names and an empty key stand for them.
    target: Target,
    url: Url,
    run: String,
    /// Process id and the kernel's process number.
    bound: OnceLock<(i32, u64)>,
    ended: CancellationToken,
    why: OnceLock<End>,
    running: AtomicUsize,
    /// Emptied the moment the grant ends, whoever still holds the grant.
    secrets: Mutex<Option<Secrets>>,
}

struct Secrets {
    key: Option<Zeroizing<String>>,
    headers: Vec<(String, Zeroizing<String>)>,
    /// The client of the last connect, kept while the name still gives the same addresses.
    client: Option<(Vec<SocketAddr>, gateway_http::Client)>,
}

impl Live {
    fn secrets(&self) -> MutexGuard<'_, Option<Secrets>> {
        self.secrets.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What is left of an ended grant, until its process is gone: no key.
#[derive(Clone)]
struct Gone {
    caller: (i32, u64),
    reason: End,
    provider: String,
    name: String,
    api: Api,
    run: String,
}

#[derive(Default)]
struct State {
    listening: bool,
    grants: Vec<Arc<Live>>,
    gone: Vec<Gone>,
}

impl State {
    fn end(&mut self, live: &Arc<Live>, reason: End) {
        let Some(at) = self.grants.iter().position(|g| Arc::ptr_eq(g, live)) else { return };
        self.grants.remove(at);
        if let Some(&caller) = live.bound.get() {
            let t = &live.target;
            self.gone.push(Gone { caller, reason, provider: t.provider.clone(), name: t.name.clone(), api: t.api, run: live.run.clone() });
        }
        let _ = live.why.set(reason);
        live.ended.cancel();
        *live.secrets() = None;
    }

    fn prune(&mut self) {
        self.gone.retain(|g| lineage::number(g.caller.0) == Some(g.caller.1));
    }
}

enum Who {
    Live(Arc<Live>),
    Gone(Gone),
}

pub struct ModelProxy {
    socket: PathBuf,
    runtime: tokio::runtime::Handle,
    limits: Limits,
    connections: Arc<Semaphore>,
    /// Open connections of each calling process.
    callers: Mutex<HashMap<(i32, u64), usize>>,
    running: AtomicUsize,
    bodies: AtomicUsize,
    bodies_peak: AtomicUsize,
    state: Mutex<State>,
    #[cfg(feature = "test-hooks")]
    seams: Seams,
}

/// One run's access. Dropping it revokes it and ends what is in flight.
pub struct Grant {
    proxy: Arc<ModelProxy>,
    live: Arc<Live>,
}

impl Grant {
    /// The time one check of the provider test may take.
    pub(crate) fn check_time(&self) -> Duration {
        self.proxy.check_time()
    }

    /// Why it ended, once it has.
    pub fn ended(&self) -> Option<End> {
        self.live.why.get().copied()
    }

    /// One request of the provider test (§7.4), made by Muya itself through the proxy's own way out. `path` comes after
    /// the base address; `done` says when a stream holds enough. Never from inside the runtime.
    pub(crate) fn probe(&self, ask: Ask, limit: Duration, cancel: &CancellationToken) -> Result<Reply, Failure> {
        self.proxy.runtime.block_on(async {
            let all = tokio::time::timeout(limit, self.proxy.probe(&self.live, ask));
            tokio::select! {
                r = all => r.unwrap_or(Err(Failure::Timeout)),
                _ = self.live.ended.cancelled() => Err(Failure::Ended),
                _ = cancel.cancelled() => Err(Failure::Cancelled),
            }
        })
    }

    /// Once, with the process that was just started, before it can send anything.
    pub fn bind(&self, pid: i32) -> Result<(), String> {
        let number = lineage::number(pid).ok_or(UNAVAILABLE)?;
        self.live.bound.set((pid, number)).map_err(|_| UNAVAILABLE.into())
    }

    pub fn end(self, reason: End) {
        self.proxy.lock().end(&self.live, reason);
    }

    /// What is in memory of it: a key, the number of header values, a client.
    #[cfg(feature = "test-hooks")]
    pub fn memory(&self) -> (bool, usize, bool) {
        let t = &self.live.target;
        let filled = |headers: &[(String, Zeroizing<String>)]| headers.iter().filter(|(_, v)| !v.is_empty()).count();
        let held = self.live.secrets();
        let held = held.as_ref();
        (
            t.key.as_ref().is_some_and(|k| !k.is_empty()) || held.is_some_and(|s| s.key.is_some()),
            filled(&t.headers) + held.map_or(0, |s| filled(&s.headers)),
            held.is_some_and(|s| s.client.is_some()),
        )
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        self.proxy.lock().end(&self.live, End::Over);
    }
}

type Answer = Response<Either<Full<Bytes>, Streamed>>;

impl ModelProxy {
    pub fn new(state_dir: &Path, runtime: tokio::runtime::Handle) -> Result<Arc<Self>, String> {
        #[cfg(feature = "test-hooks")]
        return Self::with_seams(state_dir, runtime, Seams::from_env());
        #[cfg(not(feature = "test-hooks"))]
        Ok(Arc::new(Self::build(state_dir, runtime, Limits::default())))
    }

    #[cfg(feature = "test-hooks")]
    pub fn with_seams(state_dir: &Path, runtime: tokio::runtime::Handle, seams: Seams) -> Result<Arc<Self>, String> {
        let mut proxy = Self::build(state_dir, runtime, seams.limits);
        proxy.seams = seams;
        Ok(Arc::new(proxy))
    }

    fn build(state_dir: &Path, runtime: tokio::runtime::Handle, limits: Limits) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            socket: state_dir.join(SOCKET),
            runtime,
            limits,
            connections: Arc::new(Semaphore::new(limits.connections)),
            callers: Mutex::default(),
            running: AtomicUsize::new(0),
            bodies: AtomicUsize::new(0),
            bodies_peak: AtomicUsize::new(0),
            state: Mutex::default(),
            #[cfg(feature = "test-hooks")]
            seams: Seams::default(),
        }
    }

    /// The time one check of the provider test may take.
    pub(crate) fn check_time(&self) -> Duration {
        self.limits.check
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn status(&self) -> Status {
        let s = self.lock();
        let holds = |g: &&Arc<Live>| g.target.auth != Auth::None || !g.target.headers.is_empty();
        Status { grants: s.grants.len(), held_keys: s.grants.iter().filter(holds).count() }
    }

    /// The most request body bytes that were ever reserved at once.
    #[cfg(feature = "test-hooks")]
    pub fn bodies_peak(&self) -> usize {
        self.bodies_peak.load(Ordering::Relaxed)
    }

    /// Ends every grant whose destination `which` picks: a lock, or a provider switched off.
    pub fn end(&self, reason: End, which: impl Fn(&Target) -> bool) {
        let mut s = self.lock();
        for live in s.grants.clone().iter().filter(|g| which(&g.target)) {
            s.end(live, reason);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The socket is opened with the first grant. `run` names it in the log.
    pub fn grant(self: &Arc<Self>, mut target: Target, run: &str) -> Result<Grant, String> {
        let url = endpoint(&target)?;
        // Refused now rather than at the first request.
        own_headers(target.auth, target.key.as_ref(), &target.headers)?;
        let mut s = self.lock();
        if !s.listening {
            self.listen().map_err(|_| UNAVAILABLE)?;
            s.listening = true;
        }
        s.prune();
        let names = target.headers.iter().map(|(n, _)| (n.clone(), Zeroizing::new(String::new()))).collect();
        let key = target.key.take();
        target.key = key.as_ref().map(|_| Zeroizing::new(String::new()));
        let secrets = Secrets { key, headers: std::mem::replace(&mut target.headers, names), client: None };
        let live = Arc::new(Live {
            target,
            url,
            run: run.into(),
            bound: OnceLock::new(),
            ended: CancellationToken::new(),
            why: OnceLock::new(),
            running: AtomicUsize::new(0),
            secrets: Mutex::new(Some(secrets)),
        });
        s.grants.push(live.clone());
        Ok(Grant { proxy: self.clone(), live })
    }

    fn listen(self: &Arc<Self>) -> std::io::Result<()> {
        // Only a left-over file is replaced: a live one belongs to another daemon.
        if std::os::unix::net::UnixStream::connect(&self.socket).is_ok() {
            return Err(ErrorKind::AddrInUse.into());
        }
        let _ = std::fs::remove_file(&self.socket);
        let listener = std::os::unix::net::UnixListener::bind(&self.socket)?;
        std::fs::set_permissions(&self.socket, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let _in = self.runtime.enter();
        let (listener, proxy) = (UnixListener::from_std(listener)?, self.clone());
        self.runtime.spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => proxy.accept(stream),
                    // Out of descriptors, for example: not a reason to stop or to spin.
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        });
        Ok(())
    }

    /// The grant of exactly this process: a child, such as Pi's shell, is another one.
    fn granted(&self, caller: (i32, u64)) -> Option<Who> {
        let mut s = self.lock();
        if let Some(live) = s.grants.iter().find(|g| g.bound.get() == Some(&caller)) {
            return Some(Who::Live(live.clone()));
        }
        s.prune();
        s.gone.iter().rev().find(|g| g.caller == caller).cloned().map(Who::Gone)
    }

    /// A caller that never had a grant gets its connection closed without an answer.
    fn accept(self: &Arc<Self>, stream: UnixStream) {
        let Ok(permit) = self.connections.clone().try_acquire_owned() else { return };
        let Some(caller) = peer(&stream).and_then(|(pid, version)| identify(pid, version)) else { return };
        let (cut, most) = match self.granted(caller) {
            Some(Who::Live(live)) => (live.ended.child_token(), PER_PROCESS),
            Some(Who::Gone(_)) => (CancellationToken::new(), PER_ENDED_PROCESS),
            None => return,
        };
        let Some(open) = self.open(caller, most) else { return };
        self.runtime.spawn(self.clone().serve(stream, caller, cut, (permit, open)));
    }

    fn open(self: &Arc<Self>, caller: (i32, u64), most: usize) -> Option<Open> {
        let mut all = self.callers.lock().unwrap_or_else(|e| e.into_inner());
        let n = all.entry(caller).or_default();
        (*n < most).then(|| {
            *n += 1;
            Open { proxy: self.clone(), caller }
        })
    }

    async fn serve(self: Arc<Self>, stream: UnixStream, caller: (i32, u64), cut: CancellationToken, _held: (OwnedSemaphorePermit, Open)) {
        let (proxy, end) = (self.clone(), cut.clone());
        let service = service_fn(move |req| proxy.clone().forward(caller, end.clone(), req));
        // Ends also when Pi closes its side, which drops the request to the provider.
        let served = http1::Builder::new()
            .max_buf_size(MAX_BUFFER)
            .timer(TokioTimer::new())
            .header_read_timeout(self.limits.header)
            .serve_connection(TokioIo::new(stream), service);
        let _ = cut.run_until_cancelled(served).await;
    }

    async fn forward(self: Arc<Self>, caller: (i32, u64), cut: CancellationToken, req: Request<Incoming>) -> Result<Answer, Error> {
        // Looked up again at every request: a kept-alive connection outlives nothing.
        let who = self.granted(caller).ok_or(ErrorKind::PermissionDenied)?;
        let (parts, mut body) = req.into_parts();
        let live = match who {
            Who::Live(live) => live,
            Who::Gone(g) => {
                let sentence = match g.reason {
                    End::Locked => format!("The Password Store was locked, so this agent has no access to {}.", g.name),
                    End::SwitchedOff => format!("{} was switched off.", g.name),
                    End::Over => "This run has ended.".into(),
                };
                self.drain(&mut body).await;
                return Ok(Record::new(&g.run, &g.provider).refuse(g.api, Refusal(401, "run_ended", sentence)));
            }
        };
        let t = &live.target;
        let record = Record::new(&live.run, &t.provider);
        let query = parts.uri.query();
        let known = parts.method == Method::POST
            && parts.uri.path() == format!("/m/{}{}", t.provider, t.api.path())
            && (query.is_none() || (t.api == Api::Messages && query == Some("beta=true")));
        if !known {
            self.drain(&mut body).await;
            return Ok(record.refuse(t.api, Refusal(404, "not_found", "Muya does not pass on this kind of request.".into())));
        }
        // The guard ends the connection when this request has lasted too long.
        let watch = Watch(self.runtime.spawn({
            let (cut, time) = (cut.clone(), self.limits.request);
            async move {
                tokio::time::sleep(time).await;
                cut.cancel();
            }
        }));
        let (data, slot) = match self.read(&live, &parts.headers, &mut body).await {
            Ok(read) => read,
            Err(Unread::Silent) => return Err(ErrorKind::TimedOut.into()),
            Err(Unread::Refused(r)) => {
                self.drain(&mut body).await;
                return Ok(record.refuse(t.api, r));
            }
        };
        if !listed(&t.models, &data) {
            return Ok(record.refuse(t.api, Refusal(403, "model_not_allowed", format!("This model is not in the list of {}.", t.name))));
        }
        let mut headers = only(&parts.headers, |n, _| PASSED_ON.contains(&n));
        // Built for this request only: between requests the values exist only where they are erased when dropped.
        let taken = live.secrets().as_ref().map(|s| (own_headers(t.auth, s.key.as_ref(), &s.headers), echoes(t.auth, s)));
        // Ended just now: its values are gone.
        let Some((own, secrets)) = taken else { return Err(ErrorKind::PermissionDenied.into()) };
        let Ok(own) = own else { return Err(ErrorKind::InvalidData.into()) };
        headers.extend(own);
        let deadline = tokio::time::Instant::now() + self.limits.first_byte;
        let late = || Refusal(504, "timeout", format!("{} did not answer in time.", t.name));
        let client = match tokio::time::timeout_at(deadline, self.route(&live)).await {
            Ok(Ok(client)) => client,
            Ok(Err(r)) => return Ok(record.refuse(t.api, r)),
            Err(_) => return Ok(record.refuse(t.api, late())),
        };
        let res = match tokio::time::timeout_at(deadline, client.post(live.url.clone()).headers(headers).body(data).send()).await {
            Ok(Ok(res)) => res,
            Ok(Err(e)) => return Ok(record.refuse(t.api, failed(&t.name, &e))),
            Err(_) => return Ok(record.refuse(t.api, late())),
        };
        let status = res.status();
        if status.is_redirection() {
            let sentence = format!("{} redirects to another address. Enter the final address.", t.name);
            return Ok(record.refuse(t.api, Refusal(502, "redirect", sentence)));
        }
        let kept = only(res.headers(), |n, v| {
            (matches!(n, "content-type" | "retry-after" | "retry-after-ms" | "request-id" | "x-request-id") || n.starts_with("x-ratelimit-") || n.starts_with("anthropic-ratelimit-"))
                && !secrets.iter().any(|s| find(v.as_bytes(), s).is_some())
        });
        let encoded = res.headers().get("content-encoding").is_some_and(|v| v != "identity");
        let mut from = gateway_http::Body::from(res);
        let mut record = record;
        record.status = status.as_u16();
        let body = if status.is_client_error() || status.is_server_error() {
            // A compressed body cannot be searched for the key, so it is not passed on.
            let text = if encoded { Vec::new() } else { self.error_body(&mut from, &secrets).await };
            record.code = "provider";
            record.bytes = text.len() as u64;
            Either::Left(Full::new(Bytes::from(text)))
        } else {
            let first = match tokio::time::timeout_at(deadline, from.frame()).await {
                Ok(Some(Ok(frame))) => frame.into_data().ok(),
                Ok(None) => None,
                Ok(Some(Err(_))) => return Ok(record.refuse(t.api, Refusal(502, "unreachable", unreachable(&t.name)))),
                Err(_) => return Ok(record.refuse(t.api, late())),
            };
            Either::Right(Streamed {
                first,
                from,
                left: self.limits.max_answer,
                idle: self.limits.idle,
                silent: Box::pin(tokio::time::sleep(self.limits.idle)),
                waiting: false,
                record,
                _slot: slot,
                _watch: watch,
            })
        };
        let mut answer = Response::new(body);
        *answer.status_mut() = status;
        *answer.headers_mut() = kept;
        Ok(answer)
    }

    async fn probe(&self, live: &Live, ask: Ask<'_>) -> Result<Reply, Failure> {
        let t = &live.target;
        let through = self.through(t, &live.url).is_some();
        let client = self.route(live).await.map_err(|r| Failure::of(r.1, through))?;
        let mut url = Url::parse(&t.base_url).map_err(|_| Failure::Unreachable { through })?;
        let path = format!("{}{}", url.path().trim_end_matches('/'), ask.path);
        url.set_path(&path);
        let taken = live.secrets().as_ref().map(|s| (own_headers(t.auth, s.key.as_ref(), &s.headers), echoes(t.auth, s)));
        let Some((Ok(own), secrets)) = taken else { return Err(Failure::Ended) };
        let mut headers = HeaderMap::new();
        for (name, value) in ask.headers {
            headers.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
        headers.extend(own);
        let request = match ask.body {
            Some(body) => client.post(url).body(body),
            None => client.get(url),
        };
        let res = request.headers(headers).send().await.map_err(|e| match failed("", &e).1 {
            "tls" => Failure::Tls,
            _ => Failure::Unreachable { through },
        })?;
        let status = res.status().as_u16();
        let text = |name: &str| res.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
        let (kind, encoded) = (text("content-type"), !["", "identity"].contains(&text("content-encoding").as_str()));
        let mut from = gateway_http::Body::from(res);
        let body = if encoded {
            // A compressed body cannot be searched for the key.
            Vec::new()
        } else if status >= 300 {
            self.error_body(&mut from, &secrets).await
        } else {
            let mut all = Vec::new();
            while all.len() < MAX_PROBE_BODY && !(ask.done)(&all) {
                match from.frame().await {
                    None => break,
                    Some(Err(_)) => return Err(Failure::Unreachable { through }),
                    Some(Ok(frame)) => all.extend_from_slice(frame.data_ref().map_or(&[][..], |d| &d[..d.len().min(MAX_PROBE_BODY - all.len())])),
                }
            }
            // A server that repeats the key does not get it into an event or a list of models.
            clean(all, false, &secrets, MAX_PROBE_BODY)
        };
        Ok(Reply { status, kind, body })
    }

    /// The HTTP proxy this destination is reached through, if any.
    fn through<'a>(&self, t: &'a Target, url: &Url) -> Option<&'a str> {
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
        let port = url.port_or_known_default().unwrap_or_default();
        let here = host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|ip| ip.to_canonical().is_loopback());
        // A key without encryption never goes to an HTTP proxy.
        if url.scheme() == "http" || here || t.network == Network::Direct || excluded(t.shell_proxy.no_proxy.as_deref(), host, port) {
            return None;
        }
        t.shell_proxy.https.as_deref().or(t.shell_proxy.all.as_deref())
    }

    /// The whole request body, after the parallel limits, and with its bytes counted before they are kept.
    async fn read(self: &Arc<Self>, live: &Arc<Live>, headers: &HeaderMap, body: &mut Incoming) -> Result<(Bytes, Slot), Unread> {
        let too_large = || Unread::Refused(Refusal(413, "too_large", "The request is larger than 32 MB.".into()));
        let busy = || Unread::Refused(Refusal(429, "busy", "Too many requests at once. Pi tries again.".into()));
        let declared = headers.get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok());
        if declared.is_some_and(|n| n > self.limits.max_body) {
            return Err(too_large());
        }
        let slot = self.slot(live).ok_or_else(busy)?;
        let mut held = Held { proxy: self.clone(), bytes: 0 };
        if declared.is_some_and(|n| !held.grow(n)) {
            return Err(busy());
        }
        let mut data = Vec::with_capacity(declared.unwrap_or(0));
        let all = async {
            while let Some(frame) = body.frame().await {
                let Ok(chunk) = frame.map_err(|_| Unread::Silent)?.into_data() else { continue };
                let size = data.len() + chunk.len();
                if size > self.limits.max_body {
                    return Err(too_large());
                }
                if size > held.bytes && !held.grow(size - held.bytes) {
                    return Err(busy());
                }
                data.extend_from_slice(&chunk);
            }
            Ok(())
        };
        tokio::time::timeout(self.limits.body, all).await.map_err(|_| Unread::Silent)??;
        // The count goes down when the last copy of the bytes is dropped.
        Ok((Bytes::from_owner(Kept { data, _held: held }), slot))
    }

    fn slot(self: &Arc<Self>, live: &Arc<Live>) -> Option<Slot> {
        let below = |n: &AtomicUsize, max: usize| n.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| (v < max).then_some(v + 1)).is_ok();
        if !below(&live.running, self.limits.per_run) {
            return None;
        }
        if !below(&self.running, self.limits.total) {
            live.running.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot { proxy: self.clone(), live: live.clone() })
    }

    /// Reads and forgets the rest of a refused request: a client that is still writing would lose the answer.
    async fn drain(&self, body: &mut Incoming) {
        let mut left = 2 * self.limits.max_body;
        let _ = tokio::time::timeout(self.limits.body, async {
            while let Some(Ok(frame)) = body.frame().await {
                let Some(rest) = left.checked_sub(frame.data_ref().map_or(0, Bytes::len)) else { return };
                left = rest;
            }
        })
        .await;
    }

    /// The client for this connect: the name is looked up and checked every time (§7.3, "Address check").
    async fn route(&self, live: &Live) -> Result<gateway_http::Client, Refusal> {
        let t = &live.target;
        let gone = || Refusal(502, "unreachable", unreachable(&t.name));
        let plain = live.url.scheme() == "http";
        let host = live.url.host_str().ok_or_else(gone)?.trim_matches(['[', ']']).to_string();
        let port = live.url.port_or_known_default().ok_or_else(gone)?;
        let literal: Option<IpAddr> = host.parse().ok();
        let through = self.through(t, &live.url);
        let mut addresses = Vec::new();
        if let Some(proxy) = through {
            if proxy.trim().to_ascii_lowercase().starts_with("socks") {
                let sentence = "Your shell sets a SOCKS proxy, which Muya cannot use. Set the network to direct.";
                return Err(Refusal(502, "proxy_unsupported", sentence.into()));
            }
            // The proxy resolves the name, so only an address literal can be checked.
            if literal.is_some_and(denied) {
                return Err(gone());
            }
        } else {
            let found = match literal {
                Some(ip) => vec![SocketAddr::new(ip, port)],
                None => tokio::time::timeout(self.limits.connect, self.lookup(&host, port)).await.map_err(|_| gone())?.map_err(|_| gone())?,
            };
            if plain {
                let inside = |a: &SocketAddr| {
                    let ip = a.ip();
                    if t.plain_http { private_address(ip) && !denied(ip) } else { ip.to_canonical().is_loopback() }
                };
                if found.is_empty() || !found.iter().all(inside) {
                    let sentence = format!("{} is no longer inside your network. The key was not sent.", t.name);
                    return Err(Refusal(502, "plain_http", sentence));
                }
            }
            vet_addresses(&host, &found).map_err(|_| gone())?;
            if literal.is_none() {
                addresses = found;
            }
        }
        let ended = || Refusal(401, "run_ended", "This run has ended.".into());
        let mut held = live.secrets();
        let cache = &mut held.as_mut().ok_or_else(ended)?.client;
        if let Some((_, client)) = cache.as_ref().filter(|(at, _)| *at == addresses) {
            return Ok(client.clone());
        }
        let mut builder = gateway_http::Client::builder()
            .no_proxy()
            .redirect(gateway_http::redirect::Policy::none())
            .retry(gateway_http::retry::never())
            .connect_timeout(self.limits.connect);
        if let Some(proxy) = through {
            builder = builder.proxy(gateway_http::Proxy::all(proxy.trim()).map_err(|_| gone())?);
        }
        if !addresses.is_empty() {
            builder = builder.resolve_to_addrs(&host, &addresses);
        }
        #[cfg(feature = "test-hooks")]
        if let Some(ca) = &self.seams.ca {
            let pem = std::fs::read(ca).map_err(|_| gone())?;
            builder = builder.tls_certs_merge([gateway_http::Certificate::from_pem(&pem).map_err(|_| gone())?]);
        }
        // The gateway's client crate, so the Mac's own trust store counts.
        let client = builder.build().map_err(|_| gone())?;
        *cache = Some((addresses, client.clone()));
        Ok(client)
    }

    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        #[cfg(feature = "test-hooks")]
        if let Some(file) = &self.seams.dns {
            use std::io::Write;
            let log = PathBuf::from(format!("{}.log", file.display()));
            writeln!(std::fs::File::options().create(true).append(true).open(log)?, "{host}")?;
            let names: HashMap<String, Vec<IpAddr>> = serde_json::from_slice(&std::fs::read(file)?)?;
            let found = names.get(host).ok_or(ErrorKind::NotFound)?;
            return Ok(found.iter().map(|ip| SocketAddr::new(*ip, port)).collect());
        }
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }

    /// The addresses of a name, for the rules of `save` and `place`; None when it does not resolve now. Never from
    /// inside the runtime.
    pub(crate) fn addresses(&self, host: &str) -> Option<Vec<IpAddr>> {
        // The timer needs the runtime, so it is made inside it.
        let found = self.runtime.block_on(async { tokio::time::timeout(self.limits.connect, self.lookup(host, 443)).await }).ok()?.ok()?;
        (!found.is_empty()).then(|| found.iter().map(SocketAddr::ip).collect())
    }

    /// The provider's error text, at most 64 KiB, without the key and the header values.
    async fn error_body(&self, from: &mut gateway_http::Body, secrets: &[Zeroizing<Vec<u8>>]) -> Vec<u8> {
        // One secret more than what is shown, so that one across the limit is still found whole.
        let want = MAX_ERROR_BODY + secrets.first().map_or(0, |s| s.len());
        let mut text = Vec::new();
        let mut cut = false;
        let all = async {
            loop {
                match from.frame().await {
                    None => break,
                    Some(Err(_)) => {
                        cut = true;
                        break;
                    }
                    Some(Ok(frame)) => {
                        text.extend_from_slice(frame.data_ref().map_or(&[][..], |d| &d[..d.len().min(want - text.len())]));
                        if text.len() >= want {
                            cut = true;
                            break;
                        }
                    }
                }
            }
        };
        let slow = tokio::time::timeout(self.limits.idle, all).await.is_err();
        clean(text, cut || slow, secrets, MAX_ERROR_BODY)
    }
}

/// The caller's process id and its version, both from one `LOCAL_PEERTOKEN`.
fn peer(stream: &UnixStream) -> Option<(i32, i32)> {
    use std::os::fd::AsRawFd;
    // `audit_token_t`: the sixth word is the process id, the eighth its version.
    let mut token = [0u32; 8];
    let mut size = std::mem::size_of_val(&token) as libc::socklen_t;
    // SAFETY: plain data, and the buffer has the size that is passed.
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERTOKEN, token.as_mut_ptr().cast(), &mut size) };
    (rc == 0 && size as usize == std::mem::size_of_val(&token)).then_some((token[5] as i32, token[7] as i32))
}

/// The process as it is bound to a grant, if `pid` still is the one the token named.
fn identify(pid: i32, version: i32) -> Option<(i32, u64)> {
    let (number, now) = lineage::identity(pid)?;
    (now == version).then_some((pid, number))
}

/// Base address, fixed path and stored query.
fn endpoint(t: &Target) -> Result<Url, String> {
    let mut url = Url::parse(&t.base_url).map_err(|_| UNAVAILABLE)?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() || url.host_str().is_none() {
        return Err(UNAVAILABLE.into());
    }
    let path = format!("{}{}", url.path().trim_end_matches('/'), t.api.path());
    url.set_path(&path);
    url.set_fragment(None);
    Ok(url)
}

/// The headers that are set after the passed-on ones: the provider's own, then the key.
fn own_headers(auth: Auth, key: Option<&Zeroizing<String>>, headers: &[(String, Zeroizing<String>)]) -> Result<HeaderMap, String> {
    let mut set = HeaderMap::new();
    let mut add = |name: HeaderName, value: &str| {
        let mut value = HeaderValue::from_str(value).map_err(|_| "A header value of this provider is not valid.")?;
        value.set_sensitive(true);
        set.insert(name, value);
        Ok::<(), String>(())
    };
    for (name, value) in headers {
        if !header_allowed(name, value) {
            return Err("A header of this provider is not allowed.".into());
        }
        add(HeaderName::from_bytes(name.as_bytes()).map_err(|_| UNAVAILABLE)?, value)?;
    }
    if auth != Auth::None {
        let key = key.filter(|k| !k.is_empty()).ok_or("This provider needs its key.")?;
        match auth {
            Auth::Bearer => add(HeaderName::from_static("authorization"), &Zeroizing::new(format!("Bearer {}", key.as_str())))?,
            _ => add(HeaderName::from_static("x-api-key"), key)?,
        }
    }
    Ok(set)
}

/// The key and header values as they may come back, plain and inside a JSON string, the longest first.
fn echoes(auth: Auth, s: &Secrets) -> Vec<Zeroizing<Vec<u8>>> {
    let mut all = Vec::new();
    let values = s.headers.iter().map(|(_, v)| v).chain(s.key.as_ref().filter(|_| auth != Auth::None));
    for value in values.filter(|v| !v.is_empty()) {
        let quoted = Zeroizing::new(serde_json::to_string(value.as_str()).unwrap_or_default());
        let inner = quoted.get(1..quoted.len().saturating_sub(1)).unwrap_or_default();
        if !inner.is_empty() && inner != value.as_str() {
            all.push(Zeroizing::new(inner.as_bytes().to_vec()));
        }
        all.push(Zeroizing::new(value.as_bytes().to_vec()));
    }
    all.sort_by_key(|s| std::cmp::Reverse(s.len()));
    all
}

fn find(in_: &[u8], what: &[u8]) -> Option<usize> {
    in_.windows(what.len()).position(|w| w == what)
}

fn clean(mut text: Vec<u8>, cut: bool, secrets: &[Zeroizing<Vec<u8>>], keep: usize) -> Vec<u8> {
    for secret in secrets {
        let mut out = Vec::with_capacity(text.len());
        let mut rest = &text[..];
        while let Some(at) = find(rest, secret) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(REMOVED);
            rest = &rest[at + secret.len()..];
        }
        out.extend_from_slice(rest);
        text = out;
    }
    // Where the text was cut off, the start of a secret may be its last bytes.
    if cut {
        let tail = secrets.iter().filter_map(|s| (1..s.len()).rev().find(|&n| text.ends_with(&s[..n]))).max().unwrap_or(0);
        text.truncate(text.len() - tail);
    }
    text.truncate(keep);
    text
}

const MAX_PROBE_BODY: usize = 2 << 20;

/// A request of the provider test.
pub(crate) struct Ask<'a> {
    pub path: &'a str,
    pub headers: &'a [(&'static str, &'static str)],
    /// None = GET.
    pub body: Option<Vec<u8>>,
    pub done: fn(&[u8]) -> bool,
}

/// An answer of the provider, without its key and header values.
pub(crate) struct Reply {
    pub status: u16,
    /// `content-type`, in lower case.
    pub kind: String,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Unreachable { through: bool },
    Tls,
    PlainHttp,
    ProxyUnsupported,
    Timeout,
    /// The grant ended: `Grant::ended` says why.
    Ended,
    Cancelled,
}

impl Failure {
    fn of(code: &str, through: bool) -> Self {
        match code {
            "tls" => Self::Tls,
            "plain_http" => Self::PlainHttp,
            "proxy_unsupported" => Self::ProxyUnsupported,
            "run_ended" => Self::Ended,
            _ => Self::Unreachable { through },
        }
    }
}

/// `NO_PROXY`: `*`, names with their subdomains, addresses and address ranges, each with an optional port.
fn excluded(list: Option<&str>, host: &str, port: u16) -> bool {
    let host = host.to_ascii_lowercase();
    let ip: Option<IpAddr> = host.parse().ok();
    list.unwrap_or_default().split(',').map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).any(|entry| {
        if entry == "*" {
            return true;
        }
        if let Some((net, bits)) = entry.split_once('/') {
            return ip.zip(net.parse().ok()).zip(bits.parse().ok()).is_some_and(|((ip, net), bits)| in_range(ip, net, bits));
        }
        // A port only after a name, an IPv4 address or a bracketed IPv6 address.
        let (name, only) = match entry.rsplit_once(':') {
            Some((n, p)) if (!n.contains(':') || n.ends_with(']')) && p.parse::<u16>().is_ok() => (n, p.parse().ok()),
            _ => (entry.as_str(), None),
        };
        if only.is_some_and(|p: u16| p != port) {
            return false;
        }
        let name = name.trim_matches(['[', ']']).trim_start_matches("*.").trim_start_matches('.');
        match (ip, name.parse::<IpAddr>()) {
            (Some(ip), Ok(other)) => ip == other,
            _ => ip.is_none() && (host == name || host.ends_with(&format!(".{name}"))),
        }
    })
}

fn in_range(ip: IpAddr, net: IpAddr, bits: u32) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => bits <= 32 && (u32::from(a) ^ u32::from(b)).checked_shr(32 - bits).unwrap_or(0) == 0,
        (IpAddr::V6(a), IpAddr::V6(b)) => bits <= 128 && (u128::from(a) ^ u128::from(b)).checked_shr(128 - bits).unwrap_or(0) == 0,
        _ => false,
    }
}

/// The body names one model of the list, under exactly one top-level key `model`: no second one and no other spelling
/// of it, which a server could read instead. Read without building the whole document.
fn listed(models: &[String], body: &[u8]) -> bool {
    struct Asked(String);
    impl<'de> serde::Deserialize<'de> for Asked {
        fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            struct Keys;
            impl<'de> serde::de::Visitor<'de> for Keys {
                type Value = Asked;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("a request with one model")
                }
                fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Asked, M::Error> {
                    use serde::de::Error as _;
                    let mut model = None;
                    while let Some(key) = map.next_key::<String>()? {
                        if !key.eq_ignore_ascii_case("model") {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        } else if key != "model" || model.is_some() {
                            return Err(M::Error::custom("more than one model"));
                        } else {
                            model = Some(map.next_value::<String>()?);
                        }
                    }
                    model.map(Asked).ok_or_else(|| M::Error::missing_field("model"))
                }
            }
            from.deserialize_map(Keys)
        }
    }
    serde_json::from_slice::<Asked>(body).is_ok_and(|a| models.contains(&a.0))
}

fn unreachable(name: &str) -> String {
    format!("Can't reach {name}. Check the address and VPN.")
}

/// A failed connect: a certificate that is not trusted is told apart.
fn failed(name: &str, error: &gateway_http::Error) -> Refusal {
    let mut at: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = at {
        if matches!(e.downcast_ref(), Some(rustls::Error::InvalidCertificate(_))) {
            return Refusal(502, "tls", format!("The certificate of {name} is not trusted on this Mac."));
        }
        // An `io::Error` does not name what it wraps as its source.
        at = match e.downcast_ref::<Error>().and_then(Error::get_ref) {
            Some(inner) => Some(inner),
            None => e.source(),
        };
    }
    Refusal(502, "unreachable", unreachable(name))
}

fn only(from: &HeaderMap, keep: impl Fn(&str, &HeaderValue) -> bool) -> HeaderMap {
    from.iter().filter(|(n, v)| keep(n.as_str(), v)).map(|(n, v)| (n.clone(), v.clone())).collect()
}

struct Refusal(u16, &'static str, String);

enum Unread {
    Refused(Refusal),
    /// Pi stopped sending, or its body broke: no answer.
    Silent,
}

/// The one debug line of a request, written when it is over. Never an address, header, key, prompt or answer.
struct Record {
    run: String,
    provider: String,
    status: u16,
    code: &'static str,
    bytes: u64,
    since: Instant,
}

impl Record {
    fn new(run: &str, provider: &str) -> Self {
        Self { run: run.into(), provider: provider.into(), status: 0, code: "-", bytes: 0, since: Instant::now() }
    }

    /// The shape of the provider's format, so that Pi shows the sentence.
    fn refuse(mut self, api: Api, Refusal(status, code, message): Refusal) -> Answer {
        let body = match api {
            Api::Messages => serde_json::json!({"type": "error", "error": {"type": code, "message": message}}),
            _ => serde_json::json!({"error": {"message": message, "type": code, "code": code}}),
        }
        .to_string();
        (self.status, self.code, self.bytes) = (status, code, body.len() as u64);
        let mut answer = Response::new(Either::Left(Full::new(Bytes::from(body))));
        *answer.status_mut() = hyper::StatusCode::from_u16(status).unwrap_or(hyper::StatusCode::BAD_GATEWAY);
        answer.headers_mut().insert("content-type", HeaderValue::from_static("application/json"));
        if code == "busy" {
            answer.headers_mut().insert("retry-after", HeaderValue::from_static("1"));
        }
        answer
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        // 0: given up before there was a status.
        let class = if self.status == 0 { "-".to_string() } else { format!("{}xx", self.status / 100) };
        let ms = self.since.elapsed().as_millis();
        crate::debuglog::log(&format!("[model] run={} provider={} status={class} code={} bytes={} ms={ms}", self.run, self.provider, self.code, self.bytes));
    }
}

struct Watch(tokio::task::JoinHandle<()>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One of the requests that may run at once.
struct Slot {
    proxy: Arc<ModelProxy>,
    live: Arc<Live>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.live.running.fetch_sub(1, Ordering::SeqCst);
        self.proxy.running.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Request body bytes counted against the limit of all runs.
struct Held {
    proxy: Arc<ModelProxy>,
    bytes: usize,
}

impl Held {
    fn grow(&mut self, more: usize) -> bool {
        let max = self.proxy.limits.max_bodies;
        let Ok(before) = self.proxy.bodies.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_add(more).filter(|&n| n <= max)) else { return false };
        self.proxy.bodies_peak.fetch_max(before + more, Ordering::Relaxed);
        self.bytes += more;
        true
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.proxy.bodies.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}

struct Kept {
    data: Vec<u8>,
    _held: Held,
}

impl AsRef<[u8]> for Kept {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

/// The provider's answer, read only as fast as Pi takes it. Holds the request's place until it is over.
struct Streamed {
    first: Option<Bytes>,
    from: gateway_http::Body,
    left: u64,
    idle: Duration,
    silent: Pin<Box<tokio::time::Sleep>>,
    /// Only the time spent waiting for the provider counts, not the time Pi does not read.
    waiting: bool,
    record: Record,
    _slot: Slot,
    _watch: Watch,
}

impl Streamed {
    fn count(&mut self, data: Bytes) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        let Some(left) = self.left.checked_sub(data.len() as u64) else {
            self.record.code = "too_large";
            return Poll::Ready(Some(Err(ErrorKind::FileTooLarge.into())));
        };
        self.left = left;
        self.record.bytes += data.len() as u64;
        Poll::Ready(Some(Ok(Frame::data(data))))
    }
}

impl Body for Streamed {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        if let Some(first) = self.first.take() {
            return self.count(first);
        }
        match Pin::new(&mut self.from).poll_frame(cx) {
            Poll::Ready(next) => {
                self.waiting = false;
                match next {
                    Some(Ok(frame)) => match frame.into_data() {
                        Ok(data) => self.count(data),
                        Err(other) => Poll::Ready(Some(Ok(other))),
                    },
                    Some(Err(_)) => {
                        self.record.code = "unreachable";
                        Poll::Ready(Some(Err(ErrorKind::ConnectionAborted.into())))
                    }
                    None => Poll::Ready(None),
                }
            }
            Poll::Pending => {
                if !self.waiting {
                    let until = tokio::time::Instant::now() + self.idle;
                    self.silent.as_mut().reset(until);
                    self.waiting = true;
                }
                if self.silent.as_mut().poll(cx).is_ready() {
                    self.record.code = "timeout";
                    return Poll::Ready(Some(Err(ErrorKind::TimedOut.into())));
                }
                Poll::Pending
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.first.is_none() && self.from.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let (mut hint, first) = (self.from.size_hint(), self.first.as_ref().map_or(0, |f| f.len() as u64));
        if let Some(upper) = hint.upper() {
            hint.set_upper(upper + first);
        }
        hint.set_lower(hint.lower() + first);
        hint
    }
}

/// One open connection of a process, until serving it has ended.
struct Open {
    proxy: Arc<ModelProxy>,
    caller: (i32, u64),
}

impl Drop for Open {
    fn drop(&mut self) {
        let mut all = self.proxy.callers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = all.get_mut(&self.caller) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.caller);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ac7_a_second_spelling_of_model_is_refused() {
        let models = ["m1".to_string()];
        assert!(listed(&models, br#"{"stream":true,"model":"m1","messages":[{"Model":"other"}]}"#));
        for body in [
            r#"{"model":"m1","Model":"other"}"#,
            r#"{"MODEL":"other","model":"m1"}"#,
            r#"{"Model":"m1"}"#,
            r#"{"model":"m1","mod\u0045l":"other"}"#,
            r#"{"model":"other","model":"m1"}"#,
            r#"["m1"]"#,
        ] {
            assert!(!listed(&models, body.as_bytes()), "{body}");
        }
    }

    #[test]
    fn ac5_the_caller_is_the_process_the_token_names() {
        let me = std::process::id() as i32;
        let (number, version) = lineage::identity(me).unwrap();
        assert_eq!(identify(me, version), Some((me, number)));
        assert_eq!(identify(me, version + 1), None);
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _in = runtime.enter();
        assert_eq!(peer(&UnixStream::from_std(a).unwrap()), Some((me, version)));
    }
}
