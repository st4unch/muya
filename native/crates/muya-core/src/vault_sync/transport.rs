//! The only way the engine talks to a peer (PRD §6.2). Futures are `Send` so a host can spawn a round.

use super::manifest::Manifest;
use super::path::RelPath;
use std::fmt;
use std::future::Future;

#[derive(Debug)]
pub struct TransportError(pub String);

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "transport: {}", self.0)
    }
}

impl std::error::Error for TransportError {}

/// Implementors must bound the manifest they return and the bytes `fetch` returns; the engine also checks sizes.
pub trait SyncTransport {
    fn remote_manifest(&mut self) -> impl Future<Output = Result<Manifest, TransportError>> + Send;
    fn fetch(&mut self, p: &RelPath, hash: &str) -> impl Future<Output = Result<Vec<u8>, TransportError>> + Send;
}
