//! Frames of the vault-sync protocol (PRD §6.4): `u32` big-endian length + JSON, raw bytes for file content.
//! Everything read here comes from a peer: sizes are checked before anything is allocated.

use super::manifest::Manifest;
use super::path::RelPath;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTO: u32 = 1;
pub const ALPN: &[u8] = b"muya/vault-sync/1";
pub const MAX_REQUEST: usize = 64 * 1024;
pub const MAX_MANIFEST: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Request {
    Hello { proto: u32, vault_id: String, epoch: u64, active: String, addrs: Vec<String> },
    Manifest,
    Get { path: RelPath, hash: String },
    Changed,
    /// Pull from me now, whatever your mode is.
    PullNow,
    Claim { epoch: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
pub enum Response {
    Hello { proto: u32, vault_id: String, epoch: u64, active: String, addrs: Vec<String> },
    Manifest(Manifest),
    /// Followed by exactly `size` raw bytes.
    File { size: u64 },
    Ok,
    ClaimAck { epoch: u64, active: String },
    Refused(String),
}

#[derive(Debug)]
pub enum WireError {
    TooLarge,
    Short,
    Timeout,
    Json(serde_json::Error),
    Io(std::io::Error),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::TooLarge => f.write_str("wire: frame larger than allowed"),
            WireError::Short => f.write_str("wire: stream ended early"),
            WireError::Timeout => f.write_str("wire: peer stopped sending"),
            WireError::Json(e) => write!(f, "wire: bad frame: {e}"),
            WireError::Io(e) => write!(f, "wire: {e}"),
        }
    }
}

impl std::error::Error for WireError {}

fn io_err(e: std::io::Error) -> WireError {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        WireError::Short
    } else {
        WireError::Io(e)
    }
}

async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, body: &[u8], cap: usize) -> Result<(), WireError> {
    if body.len() > cap {
        return Err(WireError::TooLarge);
    }
    w.write_all(&(body.len() as u32).to_be_bytes()).await.map_err(WireError::Io)?;
    w.write_all(body).await.map_err(WireError::Io)?;
    w.flush().await.map_err(WireError::Io)
}

/// Reads exactly `n` bytes into a buffer that grows as bytes arrive, so a peer that lies about `n` costs nothing.
async fn read_bounded<R: AsyncRead + Unpin>(r: &mut R, n: u64) -> Result<Vec<u8>, WireError> {
    let mut buf = Vec::new();
    (&mut *r).take(n).read_to_end(&mut buf).await.map_err(io_err)?;
    if buf.len() as u64 != n {
        return Err(WireError::Short);
    }
    Ok(buf)
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R, cap: usize) -> Result<Vec<u8>, WireError> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await.map_err(io_err)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > cap {
        return Err(WireError::TooLarge);
    }
    read_bounded(r, len as u64).await
}

pub async fn write_request<W: AsyncWrite + Unpin>(w: &mut W, req: &Request) -> Result<(), WireError> {
    write_frame(w, &serde_json::to_vec(req).map_err(WireError::Json)?, MAX_REQUEST).await
}

pub async fn read_request<R: AsyncRead + Unpin>(r: &mut R) -> Result<Request, WireError> {
    serde_json::from_slice(&read_frame(r, MAX_REQUEST).await?).map_err(WireError::Json)
}

pub async fn write_response<W: AsyncWrite + Unpin>(w: &mut W, resp: &Response) -> Result<(), WireError> {
    write_frame(w, &serde_json::to_vec(resp).map_err(WireError::Json)?, MAX_MANIFEST).await
}

pub async fn read_response<R: AsyncRead + Unpin>(r: &mut R) -> Result<Response, WireError> {
    serde_json::from_slice(&read_frame(r, MAX_MANIFEST).await?).map_err(WireError::Json)
}

/// Takes exactly `expect_size` bytes; a body announced larger than `max`, one that ends early, or one that
/// goes quiet for `idle` between two reads is an error.
pub async fn read_file_body<R: AsyncRead + Unpin>(r: &mut R, expect_size: u64, max: u64, idle: Duration) -> Result<Vec<u8>, WireError> {
    if expect_size > max {
        return Err(WireError::TooLarge);
    }
    // The buffer grows as bytes arrive, so a lying `expect_size` costs nothing.
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    while (buf.len() as u64) < expect_size {
        let want = (expect_size - buf.len() as u64).min(chunk.len() as u64) as usize;
        let n = tokio::time::timeout(idle, r.read(&mut chunk[..want])).await.map_err(|_| WireError::Timeout)?.map_err(io_err)?;
        if n == 0 {
            return Err(WireError::Short);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault_sync::manifest::Entry;
    use std::time::Duration;
    use tokio::io::duplex;

    const IDLE: Duration = Duration::from_secs(30);

    fn rp(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    fn hash(c: char) -> String {
        c.to_string().repeat(64)
    }

    async fn frame(w: &mut (impl AsyncWrite + Unpin), body: &[u8]) {
        w.write_all(&(body.len() as u32).to_be_bytes()).await.unwrap();
        w.write_all(body).await.unwrap();
    }

    #[tokio::test]
    async fn request_roundtrip_each_variant() {
        let reqs = vec![
            Request::Hello { proto: PROTO, vault_id: "v".into(), epoch: 7, active: "ab".into(), addrs: vec!["127.0.0.1:1".into()] },
            Request::Manifest,
            Request::Get { path: rp("notes/a b.md"), hash: hash('a') },
            Request::Changed,
            Request::PullNow,
            Request::Claim { epoch: u64::MAX },
        ];
        let mut manifest = Manifest::default();
        manifest.entries.insert(rp("a.md"), Entry { hash: hash('b'), size: 3, mtime_ms: 9, supersedes: vec![hash('c')] });
        manifest.unsynced.insert(rp("big.bin"));
        let resps = vec![
            Response::Hello { proto: PROTO, vault_id: "v".into(), epoch: 0, active: String::new(), addrs: vec![] },
            Response::Manifest(manifest),
            Response::File { size: 12 },
            Response::Ok,
            Response::ClaimAck { epoch: 3, active: "cd".into() },
            Response::Refused("gone".into()),
        ];
        let (mut a, mut b) = duplex(1 << 16);
        for r in &reqs {
            write_request(&mut a, r).await.unwrap();
            assert_eq!(&read_request(&mut b).await.unwrap(), r);
        }
        for r in &resps {
            write_response(&mut b, r).await.unwrap();
            assert_eq!(&read_response(&mut a).await.unwrap(), r);
        }
    }

    #[tokio::test]
    async fn oversized_request_rejected_before_alloc() {
        let (mut a, mut b) = duplex(64);
        a.write_all(&(1u32 << 30).to_be_bytes()).await.unwrap();
        // `a` stays open and sends nothing more: a reader that tried to fill 1 GiB would hang, not fail.
        let out = tokio::time::timeout(Duration::from_secs(2), read_request(&mut b)).await.expect("must not wait for the body");
        assert!(matches!(out, Err(WireError::TooLarge)), "{out:?}");
        let edge = (MAX_REQUEST as u32 + 1).to_be_bytes();
        let (mut c, mut d) = duplex(64);
        c.write_all(&edge).await.unwrap();
        assert!(matches!(read_request(&mut d).await, Err(WireError::TooLarge)));
    }

    #[tokio::test]
    async fn manifest_over_cap_rejected() {
        let (mut a, mut b) = duplex(64);
        a.write_all(&(MAX_MANIFEST as u32 + 1).to_be_bytes()).await.unwrap();
        let out = tokio::time::timeout(Duration::from_secs(2), read_response(&mut b)).await.expect("must not wait for the body");
        assert!(matches!(out, Err(WireError::TooLarge)), "{out:?}");
        // The writer refuses to produce a frame the reader would reject.
        let mut big = Manifest::default();
        for i in 0..4_000 {
            big.unsynced.insert(rp(&format!("{}{i:08}.md", "x".repeat(9_000))));
        }
        let mut sink = tokio::io::sink();
        assert!(matches!(write_response(&mut sink, &Response::Manifest(big)).await, Err(WireError::TooLarge)));
    }

    #[tokio::test]
    async fn file_body_short_is_error() {
        let (mut a, mut b) = duplex(1 << 12);
        a.write_all(b"only five").await.unwrap();
        drop(a);
        assert!(matches!(read_file_body(&mut b, 100, 1000, IDLE).await, Err(WireError::Short)));
        let (mut c, mut d) = duplex(1 << 12);
        c.write_all(b"exactly").await.unwrap();
        assert_eq!(read_file_body(&mut d, 7, 1000, IDLE).await.unwrap(), b"exactly");
        let (mut e, mut f) = duplex(1 << 12);
        e.write_all(b"x").await.unwrap();
        drop(e);
        assert_eq!(read_file_body(&mut f, 0, 1000, IDLE).await.unwrap(), b"", "an empty file is a valid body");
    }

    #[tokio::test]
    async fn file_body_size_mismatch_or_over_max_rejected() {
        let (mut a, mut b) = duplex(1 << 12);
        a.write_all(&[0u8; 64]).await.unwrap();
        let out = tokio::time::timeout(Duration::from_secs(2), read_file_body(&mut b, 1 << 40, 1 << 20, IDLE)).await.expect("must not wait for bytes");
        assert!(matches!(out, Err(WireError::TooLarge)), "{out:?}");
        assert!(matches!(read_file_body(&mut b, 11, 10, IDLE).await, Err(WireError::TooLarge)));
        // More bytes than announced: only the announced count is taken, the rest stays unread in the stream.
        let (mut c, mut d) = duplex(1 << 12);
        c.write_all(b"12345678").await.unwrap();
        assert_eq!(read_file_body(&mut d, 4, 10, IDLE).await.unwrap(), b"1234");
        let mut rest = [0u8; 4];
        d.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"5678");
    }

    #[tokio::test]
    async fn hostile_path_in_get_fails_to_parse() {
        for bad in ["../etc/passwd", "/etc/passwd", "a/../../b", "a\\b", "a//b", ""] {
            let (mut a, mut b) = duplex(1 << 12);
            let body = serde_json::to_vec(&serde_json::json!({"t": "Get", "path": bad, "hash": hash('a')})).unwrap();
            frame(&mut a, &body).await;
            assert!(matches!(read_request(&mut b).await, Err(WireError::Json(_))), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn unknown_tag_is_error() {
        for body in [&br#"{"t":"Delete","path":"a.md"}"#[..], br#"{"path":"a.md"}"#, b"[]", b"not json"] {
            let (mut a, mut b) = duplex(1 << 12);
            frame(&mut a, body).await;
            assert!(matches!(read_request(&mut b).await, Err(WireError::Json(_))));
        }
        let (mut a, mut b) = duplex(1 << 12);
        frame(&mut a, br#"{"t":"Evil"}"#).await;
        assert!(matches!(read_response(&mut b).await, Err(WireError::Json(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_file_body_times_out() {
        let (mut a, mut b) = duplex(1 << 12);
        a.write_all(b"half of it").await.unwrap();
        // `a` stays open and silent. The outer limit only turns a missing timeout into a failure instead of a hang.
        let out = tokio::time::timeout(Duration::from_secs(3600), read_file_body(&mut b, 100, 1000, IDLE)).await.expect("read_file_body has no idle timeout");
        assert!(matches!(out, Err(WireError::Timeout)), "{out:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn slow_but_steady_body_succeeds() {
        let (mut a, mut b) = duplex(1 << 12);
        let writer = tokio::spawn(async move {
            for _ in 0..10 {
                tokio::time::sleep(IDLE / 2).await;
                a.write_all(&[7u8; 100]).await.unwrap();
            }
            a
        });
        let start = tokio::time::Instant::now();
        let body = read_file_body(&mut b, 1000, 10_000, IDLE).await.expect("every gap is shorter than the idle limit");
        assert_eq!(body, vec![7u8; 1000]);
        assert!(start.elapsed() > IDLE, "total time exceeded the idle limit");
        drop(writer.await.unwrap());
    }
}
