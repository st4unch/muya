//! The iroh endpoint of notes vault sync (plan P2-1, P2-2, P2-6): one connection per peer pair, one stream per request.
//! Membership is asked at the handshake and again before every request, so a revoked peer stops at once.

use iroh::address_lookup::{AddressLookup, AddressLookupBuilder, AddressLookupBuilderError, EndpointData, EndpointInfo, Error as LookupError, Item};
use iroh::endpoint::{presets, AfterHandshakeOutcome, Connection, EndpointHooks, IdleTimeout, QuicTransportConfig, RecvStream, RelayMode, SendStream, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use muya_core::vault_sync::config::Network;
use muya_core::vault_sync::serve::{read_request_timed, OpenStream};
use muya_core::vault_sync::transport::TransportError;
use muya_core::vault_sync::wire::{Request, ALPN};
use n0_future::boxed::BoxStream;
use n0_future::StreamExt;
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::Semaphore;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The current group members' public keys, read live (never cached): the host answers from the bridge registry.
pub type Members = Arc<dyn Fn() -> BoxFuture<'static, Vec<[u8; 32]>> + Send + Sync>;

/// Time to bring up a new connection; iroh itself gives up after 10 s without a reachable address.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A peer that goes silent this long loses the connection, which frees every stream that waits on it.
pub const IDLE: Duration = Duration::from_secs(60);
/// Addresses we offer or dial per peer.
pub const MAX_ADDRS: usize = 8;
/// Request streams one peer may have open on a connection at once.
pub const MAX_STREAMS: u32 = 8;
/// Incoming connections that may be in their handshake at once.
pub const MAX_HANDSHAKES: usize = 16;
/// How long a connection that lost the duplicate rule is given to answer before it is judged dead.
const PROBE: Duration = Duration::from_secs(2);
/// A connection that lost the duplicate rule keeps serving, unoffered, so a request already on it still finishes.
const SPARE_GRACE: Duration = Duration::from_secs(10);
/// How long a dial with no address waits for the LAN to answer. mDNS finds a live peer in about a second; the
/// crate itself waits 10 s before it gives up on an id that never answers.
const LOOKUP_WAIT: Duration = Duration::from_secs(4);
/// mDNS service label, `_muya-notes._udp.local`.
pub(crate) const MDNS_SERVICE: &str = "muya-notes";
const NOT_IN_GROUP: &[u8] = b"not in group";

// A group member must not be able to point our dials at this machine or at link-local services (cloud metadata).
// LAN mode never dials peer-taught global or link-local IPv6; the operator's typed address covers that case.
pub(crate) fn learnable(a: &str) -> bool {
    a.parse::<SocketAddr>().is_ok_and(|sa| match sa.ip().to_canonical() {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_loopback() || v4.is_link_local() || v4.is_broadcast() || v4.is_unspecified() || v4.is_multicast() || o[0] == 0 || o[0] >= 240 || (o[..3] == [192, 0, 0]))
        }
        std::net::IpAddr::V6(v6) => {
            let s = v6.segments();
            // NAT64 and 6to4 embed an IPv4 target we cannot judge cheaply, so both prefixes are refused outright.
            !(v6.is_loopback() || v6.is_unicast_link_local() || v6.is_unspecified() || v6.is_multicast() || (s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]) || s[0] == 0x2002)
        }
    })
}

pub(crate) fn private(a: &str) -> bool {
    a.parse::<SocketAddr>().is_ok_and(|sa| match sa.ip().to_canonical() {
        // 100.64/10 is carrier-grade NAT space, which overlay networks hand out as LAN addresses.
        std::net::IpAddr::V4(v4) => v4.is_private() || (v4.octets()[0] == 100 && v4.octets()[1] & 0xc0 == 64),
        std::net::IpAddr::V6(v6) => v6.is_unique_local(),
    })
}

/// Addresses taught by a LAN host obey the rule of peer-taught addresses and, as LAN mode, stay private.
fn lan_addr(a: &SocketAddr) -> bool {
    let a = a.to_string();
    learnable(&a) && private(&a)
}

/// Wraps an address lookup so that what it resolves keeps only LAN-usable addresses; publishing is the inner one's.
#[derive(Debug)]
struct LanOnly<T>(T);

impl<T: AddressLookup> AddressLookup for LanOnly<T> {
    fn publish(&self, data: &EndpointData) {
        self.0.publish(data);
    }

    fn resolve(&self, endpoint_id: EndpointId) -> Option<BoxStream<Result<Item, LookupError>>> {
        let inner = self.0.resolve(endpoint_id)?;
        Some(inner.filter_map(|r| r.map_or_else(|e| Some(Err(e)), |item| lan_only(item).map(Ok))).boxed())
    }
}

/// An item with no LAN address left is dropped whole.
fn lan_only(item: Item) -> Option<Item> {
    let addrs: Vec<TransportAddr> = item.ip_addrs().filter(|a| lan_addr(a)).map(|a| TransportAddr::Ip(*a)).collect();
    if addrs.is_empty() {
        return None;
    }
    let mut data = EndpointData::new(addrs);
    data.set_user_data(item.user_data());
    Some(Item::new(EndpointInfo::from_parts(item.endpoint_id(), data), item.provenance(), item.last_updated()))
}

#[derive(Debug)]
struct LanOnlyBuilder<B>(B);

impl<B: AddressLookupBuilder> AddressLookupBuilder for LanOnlyBuilder<B> {
    fn into_address_lookup(self, endpoint: &Endpoint) -> Result<impl AddressLookup, AddressLookupBuilderError> {
        Ok(LanOnly(self.0.into_address_lookup(endpoint)?))
    }
}

pub struct NetOptions {
    pub network: Network,
    /// `None` = every interface, a port chosen by the system. Tests pin loopback.
    pub bind: Option<SocketAddr>,
    pub idle: Duration,
    /// mDNS service label to announce and look up on the local network; `None` = off. Only `Network::Local` uses it.
    pub mdns: Option<String>,
}

impl NetOptions {
    /// LAN discovery is opt-in, so the caller sets `mdns` from the operator's switch.
    pub fn new(network: Network) -> Self {
        NetOptions { network, bind: None, idle: IDLE, mdns: None }
    }
}


/// One request stream: both halves of an iroh bi-directional stream behind tokio's I/O traits.
pub struct BiStream {
    send: SendStream,
    recv: RecvStream,
}

impl AsyncRead for BiStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)
    }
}

impl AsyncWrite for BiStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx)
    }
}

/// Answers the requests that arrive from members. `peer` is the connection's authenticated key (hex), never message content.
pub trait Handler: Send + Sync + 'static {
    fn handle<'a>(&'a self, peer: String, req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()>;
    /// A connection or request from `peer` (hex key) was turned away; `event` names which.
    fn denied(&self, _peer: &str, _event: &'static str) {}
}

/// Group members only (P2-2): asked at the handshake of every connection, in either direction.
struct Allow(Members, Arc<dyn Handler>);

impl std::fmt::Debug for Allow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Allow")
    }
}

impl EndpointHooks for Allow {
    async fn after_handshake<'a>(&'a self, conn: &'a Connection) -> AfterHandshakeOutcome {
        if (self.0)().await.contains(conn.remote_id().as_bytes()) {
            AfterHandshakeOutcome::Accept
        } else {
            self.1.denied(&hex(conn.remote_id().as_bytes()), "handshake_denied");
            AfterHandshakeOutcome::Reject { error_code: 403u32.into(), reason: NOT_IN_GROUP.to_vec() }
        }
    }
}

type Conns = Arc<Mutex<HashMap<[u8; 32], Connection>>>;

pub struct SyncNet {
    ep: Endpoint,
    conns: Conns,
    members: Members,
    handler: Arc<dyn Handler>,
    accept: Mutex<Option<tokio::task::JoinHandle<()>>>,
    handshakes: Arc<Semaphore>,
    lan_discovery: bool,
}

pub fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

fn live(c: &Connection) -> bool {
    c.close_reason().is_none()
}

impl SyncNet {
    /// Binds the endpoint; nothing is accepted until `serve`, so the handler can be ready first.
    pub async fn bind(seed: &[u8; 32], opts: NetOptions, members: Members, handler: Arc<dyn Handler>) -> Result<SyncNet, String> {
        let idle = IdleTimeout::try_from(opts.idle).map_err(|e| format!("idle timeout: {e}"))?;
        let mdns = opts.mdns.as_deref().filter(|_| opts.network == Network::Local);
        let make = |mdns: Option<&str>| -> Result<iroh::endpoint::Builder, String> {
            // Peers open request streams only; a cap keeps one member from holding the serve pool with idle streams.
            let transport = QuicTransportConfig::builder()
                .max_idle_timeout(Some(idle))
                .max_concurrent_bidi_streams(VarInt::from_u32(MAX_STREAMS))
                .max_concurrent_uni_streams(VarInt::from_u32(0))
                .build();
            let mut b = match opts.network {
                // Minimal has no address lookup and Disabled no relay: nothing outside this network is contacted (AC12).
                Network::Local => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
                Network::Any => Endpoint::builder(presets::N0),
            };
            if let Some(name) = mdns {
                // A private service name keeps us out of other iroh apps' lookups; found addresses are range-filtered
                // and only ever reach a key we dial by id, and the handshake allow-list still decides who is served.
                b = b.address_lookup(LanOnlyBuilder(MdnsAddressLookup::builder().service_name(name)));
            }
            if let Some(addr) = opts.bind {
                b = b.clear_ip_transports().bind_addr(addr).map_err(|e| format!("bind address: {e}"))?;
            }
            Ok(b.secret_key(SecretKey::from_bytes(seed)).alpns(vec![ALPN.to_vec()]).transport_config(transport).hooks(Allow(members.clone(), handler.clone())))
        };
        // mDNS is best effort: a LAN without multicast still syncs by typed and learned addresses.
        let first = match mdns {
            Some(name) => make(Some(name))?.bind().await.ok(),
            None => None,
        };
        let lan_discovery = first.is_some();
        let ep = match first {
            Some(ep) => ep,
            None => make(None)?.bind().await.map_err(|e| format!("iroh endpoint: {e}"))?,
        };
        Ok(SyncNet { ep, conns: Default::default(), members, handler, accept: Mutex::new(None), handshakes: Arc::new(Semaphore::new(MAX_HANDSHAKES)), lan_discovery })
    }

    /// Whether this endpoint announces and looks up peers on the local network.
    pub fn lan_discovery(&self) -> bool {
        self.lan_discovery
    }

    /// Starts accepting connections.
    pub fn serve(&self) {
        let mut accept = self.accept.lock().unwrap_or_else(|e| e.into_inner());
        if accept.is_none() {
            *accept = Some(tokio::spawn(accept_loop(self.ep.clone(), self.members.clone(), self.handler.clone(), self.conns.clone(), self.handshakes.clone())));
        }
    }

    /// A live connection to the peer (inbound or outbound) or a new one dialed at `addrs`.
    pub async fn connect(&self, peer_key: [u8; 32], addrs: &[String]) -> Result<PeerConn, String> {
        if let Some(conn) = self.peer(&peer_key) {
            return Ok(conn);
        }
        let id = EndpointId::from_bytes(&peer_key).map_err(|e| format!("peer key: {e}"))?;
        let mut addr = EndpointAddr::new(id);
        for a in addrs.iter().take(MAX_ADDRS).filter_map(|a| a.parse::<SocketAddr>().ok()) {
            addr = addr.with_ip_addr(a);
        }
        // With no address the only source is the LAN, and the crate would wait 10 s for an id that never answers.
        let by_lan = self.lan_discovery && addr.ip_addrs().next().is_none();
        let wait = if by_lan { LOOKUP_WAIT } else { CONNECT_TIMEOUT };
        let conn = tokio::time::timeout(wait, self.ep.connect(addr, ALPN))
            .await
            .map_err(|_| if by_lan { "no answer on the local network" } else { "connect timed out" }.to_string())?
            .map_err(|e| format!("connect: {e}"))?;
        // Decided here, before the caller sees the connection: a loser of a mutual dial hands back the winner.
        let local = *self.ep.id().as_bytes();
        let offered = admit(&self.conns, &conn, local, &self.members).await;
        tokio::spawn(run_conn(conn.clone(), offered, self.members.clone(), self.handler.clone(), self.conns.clone()));
        Ok(self.peer_conn(peer_key, conn))
    }

    fn peer_conn(&self, key: [u8; 32], own: Connection) -> PeerConn {
        PeerConn { conn: own, key, conns: self.conns.clone() }
    }

    /// The live connection to the peer, without dialing.
    pub fn peer(&self, key: &[u8; 32]) -> Option<PeerConn> {
        self.conns.lock().unwrap_or_else(|e| e.into_inner()).get(key).filter(|c| live(c)).cloned().map(|conn| self.peer_conn(*key, conn))
    }

    /// Addresses a peer can dial us at, as `ip:port` (at most `MAX_ADDRS`).
    pub fn local_addrs(&self) -> Vec<String> {
        let found: Vec<String> = self.ep.addr().ip_addrs().take(MAX_ADDRS).map(|a| a.to_string()).collect();
        if !found.is_empty() {
            return found;
        }
        // The address watcher can lag behind the bind; a concrete bound socket is still dialable.
        self.ep.bound_sockets().iter().filter(|a| !a.ip().is_unspecified()).take(MAX_ADDRS).map(|a| a.to_string()).collect()
    }

    /// Closes the connection of every peer that is not in `keep`: a revoke made elsewhere ends open sessions, not only new requests.
    pub fn retain(&self, keep: &[[u8; 32]]) {
        self.conns.lock().unwrap_or_else(|e| e.into_inner()).retain(|k, c| {
            let member = keep.contains(k);
            if !member {
                c.close(403u32.into(), NOT_IN_GROUP);
            }
            member
        });
    }

    pub fn drop_peer(&self, key: &[u8; 32]) {
        if let Some(c) = self.conns.lock().unwrap_or_else(|e| e.into_inner()).remove(key) {
            c.close(0u32.into(), b"dropped");
        }
    }

    /// Stops accepting, drops every connection and releases the sockets.
    pub async fn close(&self) {
        if let Some(accept) = self.accept.lock().unwrap_or_else(|e| e.into_inner()).take() {
            accept.abort();
        }
        self.conns.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.ep.close().await;
    }
}

async fn accept_loop(ep: Endpoint, members: Members, handler: Arc<dyn Handler>, conns: Conns, handshakes: Arc<Semaphore>) {
    while let Some(incoming) = ep.accept().await {
        // Beyond the bound a connection attempt is refused before any work is done for it.
        let Ok(slot) = handshakes.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let (members, handler, conns, local) = (members.clone(), handler.clone(), conns.clone(), *ep.id().as_bytes());
        tokio::spawn(async move {
            // The allow-list hook runs inside this await, before any stream exists.
            let Ok(accepting) = incoming.accept() else { return };
            let Ok(Ok(conn)) = tokio::time::timeout(CONNECT_TIMEOUT, accepting).await else { return };
            drop(slot);
            serve_conn(conn, local, members, handler, conns).await;
        });
    }
}

/// Does the peer answer on this connection? An empty finished stream is acknowledged only by a live peer.
async fn answers(c: &Connection) -> bool {
    let probe = async {
        let (mut send, _recv) = c.open_bi().await.ok()?;
        send.finish().ok()?;
        send.stopped().await.ok()
    };
    tokio::time::timeout(PROBE, probe).await.ok().flatten().is_some()
}

/// Registers `conn` as the offered connection to its peer, or leaves it a spare (`false`).
/// Two Macs that dial each other at once make two connections; each side keeps the one whose dialer has the lower
/// key, so both agree. A connection from the peer is proof it is alive now, so an older one that wins the rule must
/// still answer before it is preferred: a peer that died without a close frame looks live until the idle timeout.
/// Lets a connection that is no longer offered finish what it carries, then closes it. `retain` cannot see a spare,
/// so a revoke inside the grace is caught here instead of waiting it out.
async fn retire(spare: Connection, members: Members, why: &'static [u8]) {
    let key = *spare.remote_id().as_bytes();
    let end = tokio::time::Instant::now() + SPARE_GRACE;
    while live(&spare) && tokio::time::Instant::now() < end {
        if !members().await.contains(&key) {
            return spare.close(403u32.into(), NOT_IN_GROUP);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    spare.close(0u32.into(), why);
}

async fn admit(conns: &Conns, conn: &Connection, local: [u8; 32], members: &Members) -> bool {
    let key = *conn.remote_id().as_bytes();
    let client_of = |c: &Connection| if c.side().is_client() { local } else { key };
    let rival = conns
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .filter(|o| o.stable_id() != conn.stable_id() && live(o) && client_of(o) != client_of(conn) && client_of(o) < client_of(conn))
        .cloned();
    if let Some(old) = rival {
        if answers(&old).await {
            return false;
        }
        old.close(0u32.into(), b"unresponsive");
    }
    let older = conns.lock().unwrap_or_else(|e| e.into_inner()).insert(key, conn.clone());
    // A connection that is no longer offered must not stay open, or a later revoke would miss it.
    if let Some(old) = older.filter(|o| o.stable_id() != conn.stable_id()) {
        if live(&old) && client_of(&old) != client_of(conn) {
            // The loser of a mutual dial may carry a request right now; each request still checks membership.
            tokio::spawn(retire(old, members.clone(), b"replaced"));
        } else {
            old.close(0u32.into(), b"replaced");
        }
    }
    true
}

/// Serves the streams a peer opens on one connection until it closes. Each stream is one request.
async fn serve_conn(conn: Connection, local: [u8; 32], members: Members, handler: Arc<dyn Handler>, conns: Conns) {
    let offered = admit(&conns, &conn, local, &members).await;
    run_conn(conn, offered, members, handler, conns).await;
}

async fn run_conn(conn: Connection, offered: bool, members: Members, handler: Arc<dyn Handler>, conns: Conns) {
    if offered {
        serve_streams(conn, members, handler, conns).await;
    } else {
        tokio::select! {
            _ = serve_streams(conn.clone(), members.clone(), handler, conns) => {}
            _ = retire(conn, members, b"duplicate") => {}
        }
    }
}

async fn serve_streams(conn: Connection, members: Members, handler: Arc<dyn Handler>, conns: Conns) {
    let key = *conn.remote_id().as_bytes();
    while let Ok((send, recv)) = conn.accept_bi().await {
        let (conn, members, handler) = (conn.clone(), members.clone(), handler.clone());
        tokio::spawn(async move {
            let mut stream = BiStream { send, recv };
            let Ok(req) = read_request_timed(&mut stream).await else { return };
            // P2-2: membership is looked up again for every request, so a revoke is felt on the very next one.
            if !members().await.contains(&key) {
                handler.denied(&hex(&key), "request_denied");
                conn.close(403u32.into(), NOT_IN_GROUP);
                return;
            }
            handler.handle(hex(&key), req, &mut stream).await;
            let _ = stream.send.finish();
        });
    }
    let mut map = conns.lock().unwrap_or_else(|e| e.into_inner());
    if map.get(&key).is_some_and(|c| c.stable_id() == conn.stable_id()) {
        map.remove(&key);
    }
}

#[derive(Clone)]
pub struct PeerConn {
    conn: Connection,
    key: [u8; 32],
    conns: Conns,
}

impl PeerConn {
    /// The connection to use now: the one offered for this peer, else the one this handle was made with.
    fn current(&self) -> Connection {
        self.conns.lock().unwrap_or_else(|e| e.into_inner()).get(&self.key).filter(|c| live(c)).cloned().unwrap_or_else(|| self.conn.clone())
    }

    /// `Some(true)` when traffic flows over a direct path, `Some(false)` over a relay, `None` when no path is selected.
    pub fn is_direct(&self) -> Option<bool> {
        self.current().paths().iter().find(|p| p.is_selected()).map(|p| p.is_ip())
    }
}

impl OpenStream for PeerConn {
    type S = BiStream;
    fn open(&mut self) -> impl Future<Output = Result<BiStream, TransportError>> + Send {
        let conn = self.current();
        async move {
            let (send, recv) = conn.open_bi().await.map_err(|e| TransportError(format!("open stream: {e}")))?;
            Ok(BiStream { send, recv })
        }
    }
}

/// An IPv4 interface that is up, running, multicast-capable and has a LAN-private address (discovery drops every
/// other address): without one no mDNS test can say anything, so those tests skip.
#[cfg(test)]
pub(crate) fn multicast_interface() -> bool {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that is read here and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return false;
        }
        let (mut found, mut cur) = (false, list);
        while !cur.is_null() {
            let i = &*cur;
            let want = (libc::IFF_UP | libc::IFF_RUNNING | libc::IFF_MULTICAST) as u32;
            if !i.ifa_addr.is_null() && i.ifa_addr.read().sa_family as i32 == libc::AF_INET && i.ifa_flags & want == want {
                let ip = std::net::Ipv4Addr::from(u32::from_be((*(i.ifa_addr as *const libc::sockaddr_in)).sin_addr.s_addr));
                found |= private(&format!("{ip}:1"));
            }
            cur = i.ifa_next;
        }
        libc::freeifaddrs(list);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use muya_core::vault_sync::serve::hello;
    use muya_core::vault_sync::wire::{write_request, write_response, Response, PROTO};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Count {
        hits: Arc<AtomicUsize>,
        peer: Arc<Mutex<String>>,
    }

    impl Handler for Count {
        fn handle<'a>(&'a self, peer: String, req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                self.hits.fetch_add(1, Ordering::SeqCst);
                *self.peer.lock().unwrap() = peer;
                if matches!(req, Request::Hello { .. }) {
                    let resp = Response::Hello { proto: PROTO, vault_id: "v".into(), epoch: 0, active: String::new(), addrs: vec![] };
                    let _ = write_response(stream, &resp).await;
                }
            })
        }
    }

    struct Node {
        net: SyncNet,
        key: [u8; 32],
        allowed: Arc<Mutex<Vec<[u8; 32]>>>,
        hits: Arc<AtomicUsize>,
        peer: Arc<Mutex<String>>,
    }

    impl Node {
        async fn new() -> Node {
            Node::with_idle(IDLE).await
        }

        async fn with_idle(idle: Duration) -> Node {
            let (hits, peer) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
            Node::with_handler(idle, |allowed| allowed, Arc::new(Count { hits: hits.clone(), peer: peer.clone() }), hits, peer).await
        }

        /// A node that announces itself and looks peers up on the local network.
        async fn with_mdns() -> Node {
            Node::with_mdns_service(MDNS_SERVICE).await
        }

        async fn with_mdns_service(service: &str) -> Node {
            let (hits, peer) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
            Node::build(rand::random(), IDLE, Some(service.to_string()), |allowed| allowed, Arc::new(Count { hits: hits.clone(), peer: peer.clone() }), hits, peer).await
        }

        /// A node with a chosen identity: a restarted daemon of the same Mac.
        async fn with_seed(seed: [u8; 32]) -> Node {
            let (hits, peer) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
            Node::build(seed, IDLE, None, |allowed| allowed, Arc::new(Count { hits: hits.clone(), peer: peer.clone() }), hits, peer).await
        }

        /// `wrap` may put a gate in front of the members oracle.
        async fn with_handler(idle: Duration, wrap: impl FnOnce(Members) -> Members, handler: Arc<dyn Handler>, hits: Arc<AtomicUsize>, peer: Arc<Mutex<String>>) -> Node {
            Node::build(rand::random(), idle, None, wrap, handler, hits, peer).await
        }

        async fn build(seed: [u8; 32], idle: Duration, mdns: Option<String>, wrap: impl FnOnce(Members) -> Members, handler: Arc<dyn Handler>, hits: Arc<AtomicUsize>, peer: Arc<Mutex<String>>) -> Node {
            let allowed: Arc<Mutex<Vec<[u8; 32]>>> = Default::default();
            let oracle = allowed.clone();
            let members: Members = wrap(Arc::new(move || {
                let now = oracle.lock().unwrap().clone();
                Box::pin(async move { now })
            }));
            // A node that announces binds every interface: its loopback address would be filtered out by the peers.
            let bind = mdns.is_none().then(|| "127.0.0.1:0".parse().unwrap());
            let opts = NetOptions { network: Network::Local, bind, idle, mdns };
            let net = SyncNet::bind(&seed, opts, members, handler).await.unwrap();
            net.serve();
            Node { key: *SecretKey::from_bytes(&seed).public().as_bytes(), net, allowed, hits, peer }
        }

        fn addrs(&self) -> Vec<String> {
            self.net.ep.bound_sockets().iter().map(|a| a.to_string()).collect()
        }

        fn allow(&self, other: &Node) {
            self.allowed.lock().unwrap().push(other.key);
        }
    }

    fn hello_req() -> Request {
        Request::Hello { proto: PROTO, vault_id: "v".into(), epoch: 0, active: String::new(), addrs: vec![] }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn member_connects_and_exchanges_hello() {
        let (a, b) = (Node::new().await, Node::new().await);
        a.allow(&b);
        b.allow(&a);
        let mut conn = a.net.connect(b.key, &b.addrs()).await.unwrap();
        let resp = hello(&mut conn, hello_req()).await.unwrap();
        assert!(matches!(resp, Response::Hello { proto: PROTO, .. }), "{resp:?}");
        assert_eq!(b.hits.load(Ordering::SeqCst), 1);
        assert_eq!(*b.peer.lock().unwrap(), hex(&a.key), "the handler gets the connection's own key");
        assert!(a.net.peer(&b.key).is_some(), "the connection is reused, not redialed");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn non_member_rejected_at_handshake() {
        let (a, b) = (Node::new().await, Node::new().await);
        a.allow(&b); // b does not list a
        // QUIC completes the client's handshake before the server's hook runs, so the dial itself may succeed (3 of 3 runs did).
        match a.net.connect(b.key, &b.addrs()).await {
            Err(_) => {}
            // Closed by the handshake hook before any stream was opened: no request is needed to find out.
            Ok(conn) => {
                let closed = tokio::time::timeout(Duration::from_secs(3), conn.conn.closed()).await;
                let why = closed.expect("the peer must close the connection at the handshake").to_string();
                assert!(why.contains("not in group"), "{why}");
            }
        }
        assert_eq!(b.hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn member_removed_mid_connection_is_refused_on_next_request() {
        let (a, b) = (Node::new().await, Node::new().await);
        a.allow(&b);
        b.allow(&a);
        let mut conn = a.net.connect(b.key, &b.addrs()).await.unwrap();
        hello(&mut conn, hello_req()).await.unwrap();
        assert_eq!(b.hits.load(Ordering::SeqCst), 1);
        b.allowed.lock().unwrap().clear(); // revoked while the connection stays up
        assert!(hello(&mut conn, hello_req()).await.is_err(), "the next request on the open connection must fail");
        assert_eq!(b.hits.load(Ordering::SeqCst), 1, "the handler never saw it");
        assert!(a.net.peer(&b.key).is_none(), "the dead connection is not offered again");
    }

    /// Yields one item with `addrs`, as the mDNS crate would for a peer it heard.
    #[derive(Debug)]
    struct Fake(Vec<&'static str>);

    impl AddressLookup for Fake {
        fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, LookupError>>> {
            let addrs = self.0.iter().map(|a| TransportAddr::Ip(a.parse().unwrap())).collect();
            Some(n0_future::stream::once(Ok(Item::new(EndpointInfo::from_parts(id, EndpointData::new(addrs)), "fake", None))).boxed())
        }
    }

    async fn resolved(addrs: Vec<&'static str>) -> Vec<Item> {
        let id = SecretKey::from_bytes(&[7; 32]).public();
        LanOnly(Fake(addrs)).resolve(id).unwrap().filter_map(Result::ok).collect().await
    }

    #[tokio::test]
    async fn the_lookup_wrapper_keeps_only_private_learnable_addresses() {
        let mixed = vec!["192.168.1.5:1", "10.0.0.3:2", "100.64.0.9:3", "[fd00::1]:4", "127.0.0.1:5", "169.254.169.254:6", "8.8.8.8:7", "[::ffff:8.8.8.8]:8", "[2001:db8::1]:9", "0.0.0.0:10"];
        let items = resolved(mixed).await;
        assert_eq!(items.len(), 1);
        let kept: Vec<String> = items[0].ip_addrs().map(|a| a.to_string()).collect();
        assert_eq!(kept, ["192.168.1.5:1", "10.0.0.3:2", "100.64.0.9:3", "[fd00::1]:4"]);
        assert_eq!(items[0].provenance(), "fake", "the rest of the item is kept");
    }

    #[tokio::test]
    async fn an_item_with_only_bad_addresses_is_dropped() {
        assert!(resolved(vec!["127.0.0.1:1", "8.8.8.8:2", "169.254.169.254:3", "0.0.0.0:4"]).await.is_empty());
    }

    /// `Some(reason)` when an mDNS test cannot say anything on this machine; the caller prints it and returns.
    fn mdns_skip(nodes: &[&Node]) -> Option<&'static str> {
        if !multicast_interface() {
            return Some("no multicast-capable interface");
        }
        nodes.iter().any(|n| !n.net.lan_discovery()).then_some("mDNS could not start here (discovery is off)")
    }

    /// Dials by key alone. One bounded attempt can end before a busy LAN answered (tests share the multicast group
    /// at once); discovery goes on in the background, so the next attempt finds what the last one heard.
    async fn connect_by_lan(from: &Node, key: [u8; 32]) -> Result<PeerConn, String> {
        let mut last = String::new();
        for _ in 0..3 {
            match from.net.connect(key, &[]).await {
                Err(e) if e.contains("no answer on the local network") => last = e,
                other => return other,
            }
        }
        Err(last)
    }

    /// Two endpoints of one machine, no address given: the second finds the first over mDNS.
    #[tokio::test(flavor = "multi_thread")]
    async fn members_find_each_other_over_mdns_with_no_address() {
        let (a, b) = (Node::with_mdns().await, Node::with_mdns().await);
        if let Some(why) = mdns_skip(&[&a, &b]) {
            eprintln!("SKIPPED members_find_each_other_over_mdns_with_no_address: {why}");
            return;
        }
        a.allow(&b);
        b.allow(&a);
        let mut conn = connect_by_lan(&a, b.key).await.expect("mDNS must supply b's address");
        let resp = hello(&mut conn, hello_req()).await.unwrap();
        assert!(matches!(resp, Response::Hello { proto: PROTO, .. }), "{resp:?}");
        assert_eq!(*b.peer.lock().unwrap(), hex(&a.key));
    }

    /// Being found is not being trusted: a device that finds us over mDNS and dials is refused at the handshake and gets nothing.
    /// ("We never dial a non-member" is proven where dials originate, in `sync_host::tests`.)
    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_found_over_mdns_that_is_not_a_member_is_refused_at_the_handshake() {
        let (a, stranger) = (Node::with_mdns().await, Node::with_mdns().await);
        if let Some(why) = mdns_skip(&[&a, &stranger]) {
            eprintln!("SKIPPED a_device_found_over_mdns_that_is_not_a_member_is_refused_at_the_handshake: {why}");
            return;
        }
        // Only the stranger lists `a`; `a` does not list the stranger.
        stranger.allow(&a);
        let why = match connect_by_lan(&stranger, a.key).await {
            // The dial itself must have found `a` by key alone: any other failure is not the refusal.
            Err(e) => {
                assert!(e.contains("not in group"), "the dial failed, but not at the handshake refusal: {e}");
                e
            }
            Ok(conn) => {
                let closed = tokio::time::timeout(Duration::from_secs(3), conn.conn.closed()).await;
                closed.expect("a must close the connection at the handshake").to_string()
            }
        };
        assert!(why.contains("not in group"), "{why}");
        assert_eq!(a.hits.load(Ordering::SeqCst), 0, "a served no request to the stranger");
        assert!(a.net.peer(&stranger.key).is_none() && stranger.net.peer(&a.key).is_none());
    }

    /// An mDNS setup that fails (here: a service name that is not a valid DNS label) must not stop the endpoint.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_mdns_setup_leaves_a_working_endpoint_without_discovery() {
        let bad = "x".repeat(80);
        let (a, b) = (Node::with_mdns_service(&bad).await, Node::new().await);
        assert!(!a.net.lan_discovery(), "discovery is reported off");
        a.allow(&b);
        b.allow(&a);
        let mut conn = a.net.connect(b.key, &b.addrs()).await.expect("a typed address still works");
        let resp = hello(&mut conn, hello_req()).await.unwrap();
        assert!(matches!(resp, Response::Hello { proto: PROTO, .. }), "{resp:?}");
    }

    /// With mDNS on, a member nobody answers for must not hold `connect` for the crate's 10 s lookup window.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_member_that_never_answers_is_given_up_on_quickly() {
        let a = Node::with_mdns().await;
        if let Some(why) = mdns_skip(&[&a]) {
            eprintln!("SKIPPED a_member_that_never_answers_is_given_up_on_quickly: {why}");
            return;
        }
        let ghost = *SecretKey::from_bytes(&rand::random()).public().as_bytes();
        a.allowed.lock().unwrap().push(ghost);
        let started = std::time::Instant::now();
        let res = a.net.connect(ghost, &[]).await;
        let took = started.elapsed();
        eprintln!("MEASURED connect to an unanswering member with no address, mDNS on: {took:?} ({res:?})", res = res.as_ref().err());
        assert!(res.is_err());
        assert!(took < LOOKUP_WAIT + Duration::from_secs(2), "{took:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn local_mode_binds_only_expected_sockets() {
        let n = Node::new().await;
        let bound = n.net.ep.bound_sockets();
        assert!(!bound.is_empty() && bound.iter().all(|s| s.ip().is_loopback()), "{bound:?}");
        let addr = n.net.ep.addr();
        assert_eq!(addr.relay_urls().count(), 0, "Local mode has no relay: {addr:?}");
        assert!(addr.ip_addrs().all(|s| s.ip().is_loopback()), "{addr:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_member_cannot_keep_more_than_the_stream_cap_open() {
        let (a, b) = (Node::new().await, Node::new().await);
        a.allow(&b);
        b.allow(&a);
        let mut conn = a.net.connect(b.key, &b.addrs()).await.unwrap();
        let mut held = Vec::new();
        for _ in 0..MAX_STREAMS {
            held.push(tokio::time::timeout(Duration::from_secs(5), conn.open()).await.expect("within the cap a stream opens").unwrap());
        }
        let over = tokio::time::timeout(Duration::from_secs(1), conn.open()).await;
        assert!(over.is_err(), "the stream over the cap must wait for credit");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unfinished_handshakes_are_bounded_and_a_member_still_gets_in() {
        let entered = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (e, o) = (entered.clone(), open.clone());
        let gate = move |inner: Members| -> Members {
            Arc::new(move || {
                let (inner, e, o) = (inner.clone(), e.clone(), o.clone());
                Box::pin(async move {
                    e.fetch_add(1, Ordering::SeqCst);
                    while !o.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    inner().await
                })
            })
        };
        let (hits, peer) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
        let b = Node::with_handler(IDLE, gate, Arc::new(Count { hits: hits.clone(), peer: peer.clone() }), hits, peer).await;
        let mut probes = Vec::new();
        let mut clients = Vec::new();
        for _ in 0..MAX_HANDSHAKES + 14 {
            let c = Node::new().await;
            c.allow(&b);
            let (key, addrs) = (b.key, b.addrs());
            let c = Arc::new(c);
            let c2 = c.clone();
            probes.push(tokio::spawn(async move { let _ = c2.net.connect(key, &addrs).await; }));
            clients.push(c);
        }
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let stuck = entered.load(Ordering::SeqCst);
        assert!(stuck > 0 && stuck <= MAX_HANDSHAKES, "{stuck} handshakes were let in at once");
        open.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let member = Node::new().await;
        b.allow(&member);
        member.allow(&b);
        // The pile drains within a poll or two; an attempt made before that is refused, as designed, and the tick retries.
        let mut conn = loop {
            match tokio::time::timeout(Duration::from_secs(5), member.net.connect(b.key, &b.addrs())).await {
                Ok(Ok(conn)) => break conn,
                _ if started.elapsed() < Duration::from_secs(25) => tokio::time::sleep(Duration::from_millis(300)).await,
                other => panic!("a member could not connect once the pile was gone: {:?}", other.map(|r| r.map(|_| ()))),
            }
        };
        hello(&mut conn, hello_req()).await.unwrap();
        for p in probes {
            p.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_connection_replaces_and_closes_the_first() {
        let (a, b) = (Node::new().await, Node::new().await);
        a.allow(&b);
        b.allow(&a);
        let first = a.net.connect(b.key, &b.addrs()).await.unwrap();
        let again = a.net.ep.connect(EndpointAddr::new(EndpointId::from_bytes(&b.key).unwrap()).with_ip_addr(b.net.ep.bound_sockets()[0]), ALPN).await.unwrap();
        tokio::spawn(serve_conn(again.clone(), *a.net.ep.id().as_bytes(), a.net.members.clone(), a.net.handler.clone(), a.net.conns.clone()));
        let closed = tokio::time::timeout(Duration::from_secs(3), first.conn.closed()).await;
        assert!(closed.is_ok(), "the older connection of the same peer must be closed");
        // The insert runs on its own task; the other side may close the old connection first.
        let mut offered = false;
        for _ in 0..60 {
            offered = a.net.peer(&b.key).is_some_and(|c| c.conn.stable_id() == again.stable_id());
            if offered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(offered, "the newer one is the one offered");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_peers_dialing_each_other_at_once_keep_one_connection() {
        for round in 0..20 {
            let (a, b) = (Node::new().await, Node::new().await);
            a.allow(&b);
            b.allow(&a);
            let (addr_a, addr_b) = (a.addrs(), b.addrs());
            let (ra, rb) = tokio::join!(a.net.connect(b.key, &addr_b), b.net.connect(a.key, &addr_a));
            let (mut ra, mut rb) = (ra.unwrap(), rb.unwrap());
            // What `connect` hands back must carry a request at once, whichever side of the tie-break it was on.
            let (x, y) = tokio::join!(hello(&mut ra, hello_req()), hello(&mut rb, hello_req()));
            assert!(x.is_ok() && y.is_ok(), "round {round}: a request on the returned connection failed: {:?} / {:?}", x.err(), y.err());
            // The inserts run on their own tasks: wait for both sides to settle on one live connection.
            let mut agreed = false;
            for _ in 0..60 {
                let (ca, cb) = (a.net.peer(&b.key), b.net.peer(&a.key));
                agreed = matches!((&ca, &cb), (Some(x), Some(y)) if x.conn.side() != y.conn.side());
                if agreed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(agreed, "both sides must keep the same connection");
            let mut conn = a.net.peer(&b.key).unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(hello(&mut conn, hello_req()).await.is_ok(), "the kept connection carries a request");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_revoke_also_closes_the_spare_of_a_mutual_dial() {
        for round in 0..5 {
            let (a, b) = (Node::new().await, Node::new().await);
            a.allow(&b);
            b.allow(&a);
            let (addr_a, addr_b) = (a.addrs(), b.addrs());
            let (ra, rb) = tokio::join!(a.net.connect(b.key, &addr_b), b.net.connect(a.key, &addr_a));
            let (ra, rb) = (ra.unwrap(), rb.unwrap());
            tokio::time::sleep(Duration::from_millis(500)).await;
            // What the host does on a revoke: the member is gone and `retain` drops its offered connection.
            a.allowed.lock().unwrap().clear();
            a.net.retain(&[]);
            let mut closed = false;
            for _ in 0..40 {
                closed = !live(&ra.conn) && !live(&rb.conn);
                if closed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(closed, "round {round}: a connection to the revoked peer outlived the revoke");
        }
    }

    /// Writes chunks until the stream breaks, then says so.
    struct Endless {
        ended: Arc<AtomicUsize>,
    }

    impl Handler for Endless {
        fn handle<'a>(&'a self, _peer: String, _req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                let chunk = vec![7u8; 16 * 1024];
                while tokio::io::AsyncWriteExt::write_all(stream, &chunk).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                self.ended.fetch_add(1, Ordering::SeqCst);
            })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_being_served_stops_when_its_member_is_removed() {
        let ended = Arc::new(AtomicUsize::new(0));
        let (hits, peer) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
        let b = Node::with_handler(IDLE, |m| m, Arc::new(Endless { ended: ended.clone() }), hits, peer).await;
        let a = Node::new().await;
        a.allow(&b);
        b.allow(&a);
        let mut conn = a.net.connect(b.key, &b.addrs()).await.unwrap();
        let mut s = conn.open().await.unwrap();
        write_request(&mut s, &Request::Changed).await.unwrap();
        let mut buf = vec![0u8; 64 * 1024];
        assert!(tokio::io::AsyncReadExt::read(&mut s, &mut buf).await.unwrap() > 0, "the body is flowing");
        // The host's tick does exactly this for a member that left the group.
        b.allowed.lock().unwrap().clear();
        b.net.retain(&[]);
        let end = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match tokio::io::AsyncReadExt::read(&mut s, &mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
            }
        })
        .await;
        assert!(end.is_ok(), "the reader must be cut off");
        for _ in 0..50 {
            if ended.load(Ordering::SeqCst) == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the serving side kept writing");
    }

    /// Answers every request with the real serving code over a throwaway vault.
    struct Serving {
        local: Arc<muya_core::vault_sync::serve::Local>,
        group: Arc<Mutex<muya_core::vault_sync::group::GroupState>>,
        me: String,
        _dir: tempfile::TempDir,
    }

    impl Handler for Serving {
        fn handle<'a>(&'a self, peer: String, req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                let _ = muya_core::vault_sync::serve::serve_request(&self.local, &self.group, &self.me, &peer, req, stream).await;
            })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_claim_with_a_huge_epoch_over_the_wire_does_not_move_the_epoch() {
        use muya_core::vault_sync::serve::{send_claim, Local};
        use muya_core::vault_sync::{Limits, SyncState};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("vault/.obsidian")).unwrap();
        let local = Arc::new(Local::new(dir.path().join("vault"), SyncState { dir: dir.path().join("state") }, Limits::default(), "v".into(), vec![], Duration::ZERO));
        let group: Arc<Mutex<muya_core::vault_sync::group::GroupState>> = Default::default();
        let serving = Serving { local, group: group.clone(), me: "b".into(), _dir: dir };
        let (hits, peer) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
        let b = Node::with_handler(IDLE, |m| m, Arc::new(serving), hits, peer).await;
        let a = Node::new().await;
        a.allow(&b);
        b.allow(&a);
        let mut conn = a.net.connect(b.key, &b.addrs()).await.unwrap();
        let before = group.lock().unwrap().clone();
        let _ = send_claim(&mut conn, u64::MAX, &hex(&a.key)).await;
        let after = group.lock().unwrap().clone();
        assert_eq!((after.epoch, after.active.clone()), (before.epoch, before.active.clone()), "a forged epoch must not move the group");
        let sane = send_claim(&mut conn, before.epoch + 1, &hex(&a.key)).await;
        assert!(sane.is_ok(), "an ordinary claim still works: {sane:?}");
        assert_eq!(group.lock().unwrap().epoch, before.epoch + 1);
    }

    /// Forwards UDP between a client and `to`; while `blackhole` is set every packet is dropped, like a vanished peer.
    async fn proxy(to: SocketAddr, blackhole: Arc<std::sync::atomic::AtomicBool>) -> SocketAddr {
        use tokio::net::UdpSocket;
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let client: Arc<Mutex<Option<SocketAddr>>> = Default::default();
        let (f, b, c, h) = (front.clone(), back.clone(), client.clone(), blackhole.clone());
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = f.recv_from(&mut buf).await {
                *c.lock().unwrap() = Some(from);
                if !h.load(Ordering::SeqCst) {
                    let _ = b.send_to(&buf[..n], to).await;
                }
            }
        });
        let (f, b, c) = (front.clone(), back, client);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, _)) = b.recv_from(&mut buf).await {
                let to = *c.lock().unwrap();
                if let (false, Some(to)) = (blackhole.load(Ordering::SeqCst), to) {
                    let _ = f.send_to(&buf[..n], to).await;
                }
            }
        });
        front.local_addr().unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_that_died_silently_is_replaced_by_its_fresh_connection() {
        // The old connection is the one we dialed and our key is the lower one, so the duplicate rule favours it.
        let (a, seed) = loop {
            let a = Node::new().await;
            let seed: [u8; 32] = rand::random();
            if a.key < *SecretKey::from_bytes(&seed).public().as_bytes() {
                break (a, seed);
            }
        };
        let old_peer = Node::with_seed(seed).await;
        a.allow(&old_peer);
        old_peer.allow(&a);
        let blackhole = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let via = proxy(old_peer.net.ep.bound_sockets()[0], blackhole.clone()).await;
        let mut first = a.net.connect(old_peer.key, &[via.to_string()]).await.unwrap();
        hello(&mut first, hello_req()).await.unwrap();
        blackhole.store(true, Ordering::SeqCst); // the peer vanishes without a close frame
        let reborn = Node::with_seed(seed).await;
        reborn.allow(&a);
        a.allow(&reborn);
        let started = std::time::Instant::now();
        let mut conn = reborn.net.connect(a.key, &a.addrs()).await.unwrap();
        let answered = tokio::time::timeout(Duration::from_secs(10), hello(&mut conn, hello_req())).await;
        assert!(answered.is_ok_and(|r| r.is_ok()), "the fresh connection must be usable long before the idle timeout (took {:?})", started.elapsed());
        let mut offered = false;
        for _ in 0..60 {
            offered = a.net.peer(&reborn.key).is_some_and(|c| c.conn.stable_id() != first.conn.stable_id());
            if offered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(offered, "the dead connection must stop being offered");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_peer_loses_the_connection_after_the_idle_timeout() {
        // The idle timeout must exceed iroh's 5 s keep-alive, or a healthy idle connection would drop.
        let idle = Duration::from_secs(7);
        let (a, b) = (Node::with_idle(idle).await, Node::with_idle(idle).await);
        a.allow(&b);
        b.allow(&a);
        let blackhole = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let via = proxy(b.net.ep.bound_sockets()[0], blackhole.clone()).await;
        let mut conn = a.net.connect(b.key, &[via.to_string()]).await.unwrap();
        hello(&mut conn, hello_req()).await.unwrap();
        blackhole.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let why = tokio::time::timeout(idle + Duration::from_secs(8), conn.conn.closed()).await.expect("the dead connection must be closed by the idle timeout");
        let took = started.elapsed();
        assert!(why.to_string().contains("timed out"), "{why}");
        assert!(took >= Duration::from_secs(4), "closed far too early: {took:?}");
    }
}
