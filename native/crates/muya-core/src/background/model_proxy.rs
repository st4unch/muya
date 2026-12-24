//! The model proxy (docs/prd-agent-model-providers.md §7.3): Pi reaches a custom model only through this Unix socket,
//! which answers only the process bound to a grant, named by the kernel.
// Not yet: model list, query, key and headers, limits, times, address check, HTTP proxy, end reasons, error bodies, audit.

use super::lineage;
use gateway_http::header::{HeaderMap, HeaderName};
use http_body_util::{BodyExt, Either, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use std::io::{Error, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio_util::sync::CancellationToken;

/// The Pi extension that leads requests here.
pub const FETCH_EXTENSION: &str = include_str!("pi/model_fetch.js");

const SOCKET: &str = "model.sock";
const MAX_BODY: usize = 32 << 20;
/// What may wait for Pi to read it, per request. The provider is read no faster.
const MAX_BUFFER: usize = 256 << 10;
const UNAVAILABLE: &str = "Muya could not open its model connection.";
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

/// Where a run's requests go.
#[derive(Debug, Clone)]
pub struct Target {
    /// `muya-…`, the name in Pi's requests.
    pub provider: String,
    /// For the sentences Pi shows.
    pub name: String,
    pub api: Api,
    pub base_url: String,
}

struct Live {
    target: Target,
    /// Process id and the kernel's process number.
    bound: OnceLock<(i32, u64)>,
    ended: CancellationToken,
}

#[derive(Default)]
struct State {
    listening: bool,
    grants: Vec<Arc<Live>>,
}

pub struct ModelProxy {
    socket: PathBuf,
    runtime: tokio::runtime::Handle,
    client: gateway_http::Client,
    state: Mutex<State>,
}

/// One run's access. Dropping it revokes it and ends what is in flight.
pub struct Grant {
    proxy: Arc<ModelProxy>,
    live: Arc<Live>,
}

impl Grant {
    /// Once, with the process that was just started, before it can send anything.
    pub fn bind(&self, pid: i32) -> Result<(), String> {
        let number = lineage::number(pid).ok_or(UNAVAILABLE)?;
        self.live.bound.set((pid, number)).map_err(|_| UNAVAILABLE.into())
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        self.live.ended.cancel();
        self.proxy.lock().grants.retain(|g| !Arc::ptr_eq(g, &self.live));
    }
}

type Answer = Response<Either<Full<Bytes>, gateway_http::Body>>;

impl ModelProxy {
    pub fn new(state_dir: &Path, runtime: tokio::runtime::Handle) -> Result<Arc<Self>, String> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        // The gateway's client crate, so the Mac's own trust store counts.
        let client = gateway_http::Client::builder()
            .no_proxy()
            .redirect(gateway_http::redirect::Policy::none())
            .retry(gateway_http::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| UNAVAILABLE)?;
        Ok(Arc::new(Self { socket: state_dir.join(SOCKET), runtime, client, state: Mutex::default() }))
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The socket is opened with the first grant.
    pub fn grant(self: &Arc<Self>, target: Target) -> Result<Grant, String> {
        let mut s = self.lock();
        if !s.listening {
            self.listen().map_err(|_| UNAVAILABLE)?;
            s.listening = true;
        }
        let live = Arc::new(Live { target, bound: OnceLock::new(), ended: CancellationToken::new() });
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
    fn granted(&self, caller: (i32, u64)) -> Option<Arc<Live>> {
        self.lock().grants.iter().find(|g| g.bound.get() == Some(&caller)).cloned()
    }

    /// A caller without a grant gets its connection closed without an answer.
    fn accept(self: &Arc<Self>, stream: UnixStream) {
        let pid = stream.peer_cred().ok().and_then(|c| c.pid());
        let Some(caller) = pid.and_then(|p| Some((p, lineage::number(p)?))) else { return };
        let Some(live) = self.granted(caller) else { return };
        let proxy = self.clone();
        self.runtime.spawn(async move {
            let service = service_fn(move |req| proxy.clone().forward(caller, req));
            // Ends also when Pi closes its side, which drops the request to the provider.
            let served = http1::Builder::new().max_buf_size(MAX_BUFFER).serve_connection(TokioIo::new(stream), service);
            let _ = live.ended.run_until_cancelled(served).await;
        });
    }

    async fn forward(self: Arc<Self>, caller: (i32, u64), req: Request<Incoming>) -> Result<Answer, Error> {
        // Looked up again at every request: a kept-alive connection outlives nothing.
        let live = self.granted(caller).ok_or(ErrorKind::PermissionDenied)?;
        let t = &live.target;
        let query = req.uri().query();
        let known = req.method() == Method::POST
            && req.uri().path() == format!("/m/{}{}", t.provider, t.api.path())
            && (query.is_none() || (t.api == Api::Messages && query == Some("beta=true")));
        if !known {
            return Ok(refuse(404, "not_found", "Muya does not pass on this kind of request."));
        }
        let headers = only(req.headers(), |n| PASSED_ON.contains(&n));
        let Ok(body) = Limited::new(req.into_body(), MAX_BODY).collect().await else {
            return Ok(refuse(413, "too_large", "The request is larger than 32 MB."));
        };
        // Nothing of the request's address is used.
        let url = format!("{}{}", t.base_url.trim_end_matches('/'), t.api.path());
        let Ok(res) = self.client.post(url).headers(headers).body(body.to_bytes()).send().await else {
            return Ok(refuse(502, "unreachable", &format!("Can't reach {}. Check the address and VPN.", t.name)));
        };
        if res.status().is_redirection() {
            return Ok(refuse(502, "redirect", &format!("{} redirects to another address. Enter the final address.", t.name)));
        }
        let mut answer = Response::builder().status(res.status());
        if let Some(h) = answer.headers_mut() {
            *h = only(res.headers(), |n| {
                matches!(n, "content-type" | "retry-after" | "retry-after-ms" | "request-id" | "x-request-id") || n.starts_with("x-ratelimit-") || n.starts_with("anthropic-ratelimit-")
            });
        }
        answer.body(Either::Right(gateway_http::Body::from(res))).map_err(Error::other)
    }
}

fn only(from: &HeaderMap, keep: impl Fn(&str) -> bool) -> HeaderMap {
    from.iter().filter(|(n, _)| keep(HeaderName::as_str(n))).map(|(n, v)| (n.clone(), v.clone())).collect()
}

/// The shape both OpenAI's and Anthropic's clients read, so that Pi shows the sentence.
fn refuse(status: u16, code: &str, message: &str) -> Answer {
    let body = serde_json::json!({"type": "error", "error": {"type": code, "code": code, "message": message}}).to_string();
    let mut answer = Response::new(Either::Left(Full::new(Bytes::from(body))));
    *answer.status_mut() = hyper::StatusCode::from_u16(status).unwrap_or(hyper::StatusCode::BAD_GATEWAY);
    answer.headers_mut().insert("content-type", hyper::header::HeaderValue::from_static("application/json"));
    answer
}
