//! Throwaway P0 spike for notes vault sync: one subcommand per question, PASS/FAIL, non-zero exit on FAIL.
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{presets, AfterHandshakeOutcome, Builder, Connection, EndpointHooks, RelayMode};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use muya_core::bridge_remote::BridgeIdentity;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};

type R<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const ALPN: &[u8] = b"muya-vault-sync-spike/0";
const MIB: usize = 1 << 20;
// DER header of an Ed25519 SubjectPublicKeyInfo; the 32 key bytes follow.
const SPKI_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

fn identity() -> R<(BridgeIdentity, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    Ok((BridgeIdentity::load_or_generate(&dir.path().to_path_buf())?, dir))
}

/// Same provider and config shape as bridge_remote.rs; includes a real in-memory TLS 1.3 handshake.
fn rustls_check() -> R<()> {
    let (id, _dir) = identity()?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(id.cert_der.clone())],
            PrivateKeyDer::try_from(id.key_der.clone())?,
        )?;
    let client = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAll))
        .with_no_client_auth();
    let mut c = rustls::ClientConnection::new(Arc::new(client), ServerName::try_from("muya-bridge")?)?;
    let mut s = rustls::ServerConnection::new(Arc::new(server))?;
    for _ in 0..10 {
        let mut buf = Vec::new();
        c.write_tls(&mut buf)?;
        s.read_tls(&mut buf.as_slice())?;
        s.process_new_packets()?;
        let mut buf = Vec::new();
        s.write_tls(&mut buf)?;
        c.read_tls(&mut buf.as_slice())?;
        c.process_new_packets()?;
        if !c.is_handshaking() && !s.is_handshaking() {
            return Ok(());
        }
    }
    Err("rustls handshake did not finish".into())
}

#[derive(Debug)]
struct AcceptAll;
impl rustls::client::danger::ServerCertVerifier for AcceptAll {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime)
        -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &rustls::DigitallySignedStruct)
        -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &rustls::DigitallySignedStruct)
        -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

#[derive(Debug)]
struct AllowList(HashSet<EndpointId>);
impl EndpointHooks for AllowList {
    async fn after_handshake<'a>(&'a self, conn: &'a Connection) -> AfterHandshakeOutcome {
        if self.0.contains(&conn.remote_id()) {
            AfterHandshakeOutcome::Accept
        } else {
            AfterHandshakeOutcome::Reject { error_code: 403u32.into(), reason: b"not in group".to_vec() }
        }
    }
}

#[derive(Debug, Clone)]
struct Echo(Arc<AtomicUsize>);
impl ProtocolHandler for Echo {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let (mut send, mut recv) = conn.accept_bi().await?;
        tokio::io::copy(&mut recv, &mut send).await?;
        send.finish()?;
        conn.closed().await;
        Ok(())
    }
}

/// Loopback only, no relay, no address lookup (Minimal preset adds none).
fn builder(sk: SecretKey) -> R<Builder> {
    Ok(Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")?
        .secret_key(sk))
}

struct Server {
    router: Router,
    addr: EndpointAddr,
    hits: Arc<AtomicUsize>,
}

async fn server(allow: Option<HashSet<EndpointId>>) -> R<Server> {
    let mut b = builder(SecretKey::generate())?;
    if let Some(ids) = allow {
        b = b.hooks(AllowList(ids));
    }
    let ep = b.bind().await?;
    let addr = EndpointAddr::new(ep.id()).with_ip_addr(ep.bound_sockets()[0]);
    let hits = Arc::new(AtomicUsize::new(0));
    let router = Router::builder(ep).accept(ALPN, Echo(hits.clone())).spawn();
    Ok(Server { router, addr, hits })
}

/// Sends 1 MiB over one bi-directional stream and checks the echo.
async fn echo_1mib(client: &Endpoint, to: EndpointAddr) -> Result<(), String> {
    let data: Vec<u8> = (0..MIB).map(|i| (i % 251) as u8).collect();
    let run = async {
        let conn = client.connect(to, ALPN).await.map_err(|e| e.to_string())?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
        let up = async {
            send.write_all(&data).await.map_err(|e| e.to_string())?;
            send.finish().map_err(|e| e.to_string())
        };
        let down = async { recv.read_to_end(2 * MIB).await.map_err(|e| e.to_string()) };
        let (u, d) = tokio::join!(up, down);
        u?;
        if d? == data { Ok(()) } else { Err("echo mismatch".to_string()) }
    };
    tokio::time::timeout(Duration::from_secs(20), run).await.map_err(|_| "timeout".to_string())?
}

async fn client(sk: SecretKey) -> R<Endpoint> {
    Ok(builder(sk)?.bind().await?)
}

async fn iroh_listed_echo() -> R<()> {
    let sk = SecretKey::generate();
    let srv = server(Some([sk.public()].into())).await?;
    let c = client(sk).await?;
    echo_1mib(&c, srv.addr.clone()).await?;
    c.close().await;
    srv.router.shutdown().await?;
    Ok(())
}

fn q1() -> R<String> {
    let _ = std::mem::size_of::<BridgeIdentity>();
    let _ = std::mem::size_of::<Endpoint>();
    Ok("muya-core and iroh linked in one binary".into())
}

async fn q2(order: &str) -> R<String> {
    match order {
        "rustls-first" => { rustls_check()?; iroh_listed_echo().await?; }
        "iroh-first" => { iroh_listed_echo().await?; rustls_check()?; }
        _ => return Err("usage: q2 rustls-first|iroh-first".into()),
    }
    let default_installed = rustls::crypto::CryptoProvider::get_default().is_some();
    Ok(format!("{order}: rustls handshake + iroh 1 MiB echo ok; process-default provider installed: {default_installed}"))
}

fn q3() -> R<String> {
    let (id, _dir) = identity()?;
    let seed_at = id.key_der.windows(4).position(|w| w == [0x04, 0x22, 0x04, 0x20]).ok_or("no Ed25519 seed in PKCS#8")? + 4;
    let seed: [u8; 32] = id.key_der[seed_at..seed_at + 32].try_into()?;
    let from_seed = SecretKey::from_bytes(&seed).public();
    let at = id.cert_der.windows(12).position(|w| w == SPKI_PREFIX).ok_or("no Ed25519 SPKI in cert")?;
    let cert_key: [u8; 32] = id.cert_der[at + 12..at + 44].try_into()?;
    let spki_hash = hex(&Sha256::digest(&id.cert_der[at..at + 44]));
    if spki_hash != id.spki_hash {
        return Err("extracted SPKI hash differs from BridgeIdentity.spki_hash".into());
    }
    if from_seed.as_bytes() != &cert_key {
        return Err("iroh public key differs from certificate SPKI key".into());
    }
    Ok(format!("pkcs8 len {} seed@{seed_at}; iroh id == cert SPKI key; spki_hash matches BridgeIdentity", id.key_der.len()))
}

async fn q4() -> R<String> {
    let listed = SecretKey::generate();
    let unlisted = SecretKey::generate();
    let srv = server(Some([listed.public()].into())).await?;
    let (lc, uc) = (client(listed).await?, client(unlisted.clone()).await?);
    echo_1mib(&lc, srv.addr.clone()).await.map_err(|e| format!("listed peer failed: {e}"))?;
    let hits_after_listed = srv.hits.load(Ordering::SeqCst);
    let rejected = echo_1mib(&uc, srv.addr.clone()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let hits = srv.hits.load(Ordering::SeqCst);
    if rejected.is_ok() || hits != hits_after_listed {
        return Err(format!("unlisted peer got in (echo ok: {}, handler hits {hits_after_listed}->{hits})", rejected.is_ok()).into());
    }
    let why = rejected.unwrap_err();
    srv.router.shutdown().await?;
    // Negative control: same unlisted peer, no hook.
    let open = server(None).await?;
    let got_in = echo_1mib(&uc, open.addr.clone()).await.is_ok() && open.hits.load(Ordering::SeqCst) == 1;
    println!("NEGATIVE-CONTROL (no hook): unlisted peer got in = {got_in} (must be true for the test to mean anything)");
    if !got_in {
        return Err("negative control failed: the hook is not what keeps the peer out".into());
    }
    Ok(format!("listed echoed 1 MiB (handler hits {hits_after_listed}); unlisted rejected before handler (hits stayed {hits}); unlisted error: {why}"))
}

async fn q5() -> R<String> {
    let sk = SecretKey::generate();
    let srv = server(Some([sk.public()].into())).await?;
    let c = client(sk).await?;
    echo_1mib(&c, srv.addr.clone()).await?;
    let pid = std::process::id().to_string();
    let out = tokio::process::Command::new("lsof").args(["-nP", "-a", "-p", &pid, "-i"]).output().await?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut socks = 0;
    for l in text.lines().skip(1) {
        let name = l.split_whitespace().filter(|t| t.contains(':')).next_back().unwrap_or("");
        println!("  lsof: {name}");
        socks += 1;
        for side in name.split("->") {
            if !(side.starts_with("127.0.0.1:") || side.starts_with("[::1]:")) {
                return Err(format!("non-loopback endpoint: {side}").into());
            }
        }
    }
    if socks == 0 {
        return Err("lsof listed no sockets; observation failed".into());
    }
    Ok(format!("{socks} inet sockets of pid, all loopback (observed with lsof -nP -a -p PID -i during the echo)"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let res = match args.get(1).map(String::as_str) {
        Some("q1") => q1(),
        Some("q2") => q2(args.get(2).map(String::as_str).unwrap_or("")).await,
        Some("q3") => q3(),
        Some("q4") => q4().await,
        Some("q5") => q5().await,
        _ => Err("usage: vault-sync-iroh-spike q1|q2 <rustls-first|iroh-first>|q3|q4|q5".into()),
    };
    match res {
        Ok(m) => println!("PASS {}: {m}", args.get(1).map(String::as_str).unwrap_or("")),
        Err(e) => {
            println!("FAIL {}: {e}", args.get(1).map(String::as_str).unwrap_or(""));
            std::process::exit(1);
        }
    }
}
