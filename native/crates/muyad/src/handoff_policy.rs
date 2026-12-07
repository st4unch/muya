//! Handoff policy seam (PRD update-keeps-sessions D23, D25): the compiled cdhash ledger, the ptyd peer check on every
//! link, and the writer lists a release uses to decline a handoff writer already in the field.

use muya_peer::{Cdhash, FallbackFacts, KernelIdentity, Peer};
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;

/// The checked-in ledger of released ptyd cdhashes, compiled into this `muyad`: a process of the user cannot change
/// what a signed binary carries, which is what makes it an anchor when a ptyd's file is gone (D25, §6.9 option 4).
pub const LEDGER_FILE: &str = include_str!("../handoff-ledger.txt");

/// D23: only a new release can decline a defective writer already in the field. Keyed by `muya_proto::build_id`
/// (`<crate>+<product>`); `MIN_WRITER_BUILD` compares the product part numerically. Empty in the first release.
pub const DENIED_WRITERS: &[&str] = &[];
pub const MIN_WRITER_BUILD: Option<&str> = None;
pub const MUST_REPLACE: &[&str] = &[];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterVerdict {
    Allowed,
    /// Denied or below the minimum: no `Handoff`, `ptyd_deferred_reason: "writer_denied"`.
    Denied,
    /// `ptyd_replace_required`: the app asks through its restart dialog; never automatic, and no `Handoff` either.
    MustReplace,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    pub denied: Vec<String>,
    pub min_writer: Option<String>,
    pub must_replace: Vec<String>,
}

impl Policy {
    pub fn compiled() -> Self {
        Self {
            denied: DENIED_WRITERS.iter().map(|s| s.to_string()).collect(),
            min_writer: MIN_WRITER_BUILD.map(str::to_owned),
            must_replace: MUST_REPLACE.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// An unparseable build under a set minimum is denied: the policy exists to fail closed on old writers.
    pub fn verdict(&self, build: &str) -> WriterVerdict {
        if self.must_replace.iter().any(|b| b == build) {
            return WriterVerdict::MustReplace;
        }
        if self.denied.iter().any(|b| b == build) {
            return WriterVerdict::Denied;
        }
        if let Some(min) = &self.min_writer {
            match (product_version(build), product_version(min)) {
                (Some(have), Some(need)) if have >= need => {}
                _ => return WriterVerdict::Denied,
            }
        }
        WriterVerdict::Allowed
    }
}

/// `0.1.0+5.0.13` -> [5, 0, 13]; a build without a product part is compared by its crate version.
pub fn product_version(build: &str) -> Option<Vec<u64>> {
    let v = build.rsplit_once('+').map_or(build, |(_, p)| p);
    v.split('.').map(|p| p.trim().parse::<u64>().ok()).collect()
}

/// Panics on a malformed line: the file is compiled in, so that is a build defect AC55 (g) catches before release.
pub fn ledger_entries() -> Vec<(String, Cdhash)> {
    // e2e variant only (build.rs `MUYA_E2E_LEDGER`, AC59): the re-cut old e2e ptyd's cdhash.
    #[cfg(feature = "e2e")]
    let extra = include_str!(concat!(env!("OUT_DIR"), "/e2e-ledger.txt"));
    #[cfg(not(feature = "e2e"))]
    let extra = "";
    LEDGER_FILE
        .lines()
        .chain(extra.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (v, h) = l.split_once(' ').unwrap_or_else(|| panic!("ledger line {l:?}"));
            let bytes = muya_proto::unhex(h.trim()).filter(|b| b.len() == 20 && h.trim() == h.trim().to_lowercase()).unwrap_or_else(|| panic!("ledger cdhash {h:?}"));
            (v.to_owned(), bytes.try_into().unwrap())
        })
        .collect()
}

pub fn ledger() -> &'static [Cdhash] {
    static L: OnceLock<Vec<Cdhash>> = OnceLock::new();
    L.get_or_init(|| ledger_entries().into_iter().map(|(_, h)| h).collect())
}

pub fn sibling_ptyd() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().map(|p| p.with_file_name("muya-ptyd"))
}

/// Validated with the full anchored requirement: only then may its cdhash admit a peer whose file is gone (D25 b).
pub fn sibling_cdhash() -> Option<Cdhash> {
    let team = muya_peer::own_team()?;
    muya_peer::static_cdhash(&sibling_ptyd()?, muya_peer::PTYD_ID, Some(&team)).ok()
}

/// The cdhash muyad pins in `Handoff`: ptyd computes the same static value for the same file, so the two agree. A build
/// without a Team ID still has the linker's ad-hoc cdhash (D15 stays testable unsigned).
pub fn pin_cdhash(sibling: &std::path::Path) -> Option<Cdhash> {
    let team = muya_peer::own_team();
    muya_peer::static_cdhash(sibling, muya_peer::PTYD_ID, team.as_deref()).ok()
}

pub fn fallback_decision(kernel: &KernelIdentity, sibling: Option<&Cdhash>) -> Result<(), String> {
    muya_peer::fallback_accepts(kernel, ledger(), sibling)
}

pub fn verify_ptyd_peer(stream: &UnixStream) -> Result<Peer, String> {
    let sibling = sibling_cdhash();
    muya_peer::verify_with_kernel_fallback(stream, &[muya_peer::PTYD_ID], ledger(), sibling.as_ref())
}

/// The same decision as `verify_ptyd_peer` with the facts injected; AC55 drives it through a real `ensure_link`.
pub fn decide_ptyd_peer(primary: Result<Peer, String>, anchored: bool, facts: impl FnOnce() -> Result<FallbackFacts, String>, sibling: Option<&Cdhash>) -> Result<Peer, String> {
    muya_peer::compose_fallback(primary, anchored, facts, ledger(), sibling)
}
