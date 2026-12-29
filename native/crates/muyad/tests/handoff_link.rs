//! AC55 (PRD update-keeps-sessions D25): `muyad` verifies the process on ptyd's socket on every link, with the
//! kernel-identity fallback anchored on the compiled cdhash ledger. `cargo test -p muyad handoff_link_verifies_ptyd_peer`.

use muya_peer::{FallbackFacts, KernelIdentity, Peer, Trust};
use muya_proto::{Control, Decoder, Frame};
use muyad::handoff_policy;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A stand-in ptyd that records every byte it receives and, when `answer`, speaks just enough protocol to be linked.
fn fake_ptyd(tag: &str, answer: bool) -> (std::path::PathBuf, Arc<Mutex<Vec<u8>>>, Dir) {
    let dir = std::path::PathBuf::from(format!("/tmp/mhl-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("p.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = got.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut w = s.try_clone().unwrap();
                let mut r = s;
                let (mut dec, mut buf) = (Decoder::default(), [0u8; 4096]);
                while let Ok(n) = r.read(&mut buf) {
                    if n == 0 {
                        return;
                    }
                    seen.lock().unwrap().extend_from_slice(&buf[..n]);
                    dec.push(&buf[..n]);
                    while let Ok(Some(Frame::Control(c))) = dec.next_frame() {
                        let reply = match c {
                            Control::Hello { .. } => Control::Welcome { major: muya_proto::PROTO_MAJOR, minor: muya_proto::PROTO_MINOR, server_build: "fake".into() },
                            Control::List => Control::Sessions { sessions: vec![] },
                            _ => Control::Ok,
                        };
                        if answer {
                            let _ = w.write_all(&Frame::Control(reply).encode());
                        }
                    }
                }
            });
        }
    });
    (sock, got, Dir(dir))
}

fn ledger_hash(version: &str) -> [u8; 20] {
    handoff_policy::ledger_entries().into_iter().find(|(v, _)| v == version).unwrap_or_else(|| panic!("{version} not in the ledger")).1
}

fn kernel(valid: bool, cdhash: Option<[u8; 20]>) -> KernelIdentity {
    // The right identifier string: it must never be what decides (D25).
    KernelIdentity { valid, cdhash, identifier: Some(muya_peer::PTYD_ID.into()) }
}

fn facts(same_uid: bool, file_gone: bool, kernel: KernelIdentity) -> FallbackFacts {
    let peer = Peer { pid: 1, uid: 0, sid: 1, trust: Trust::KernelCdhash, identifier: None, check_us: 0 };
    FallbackFacts { same_uid, file_gone, kernel, peer }
}

/// Links a real `Muyad` to a stand-in ptyd whose primary check failed, with the fallback facts injected; returns
/// whether it linked and whether the stand-in received any byte.
fn link_with(tag: &str, anchored: bool, f: FallbackFacts, sibling: Option<[u8; 20]>) -> (bool, bool) {
    let (sock, got, _dir) = fake_ptyd(tag, true);
    let m = muyad::Muyad::offline(&sock, "test");
    m.set_ptyd_verifier(Box::new(move |_| handoff_policy::decide_ptyd_peer(Err("primary refused".into()), anchored, || Ok(f.clone()), sibling.as_ref())));
    let linked = m.ensure_link().is_ok();
    assert_eq!(linked, m.is_linked());
    assert_eq!(linked, !m.ptyd_unverified());
    std::thread::sleep(Duration::from_millis(100));
    let heard = !got.lock().unwrap().is_empty();
    (linked, heard)
}

/// (a) an injected verifier returning `Err`: no link, `ptyd_unverified: true`, and the process on the socket receives
/// nothing at all — no hello, no `Upgrade`, no `Close`.
#[test]
fn handoff_link_verifies_ptyd_peer_a_refused_peer_gets_nothing() {
    let (sock, got, _dir) = fake_ptyd("a", true);
    let m = muyad::Muyad::offline(&sock, "test");
    m.set_ptyd_verifier(Box::new(|_| Err("injected refusal".into())));
    let e = m.ensure_link().unwrap_err();
    assert!(e.get_ref().is_some_and(|i| i.is::<muyad::PtydUnverified>()), "{e}");
    assert!(!muyad::is_ptyd_unavailable(&e));
    assert!(!m.is_linked());
    assert!(m.ptyd_unverified());
    assert_eq!(m.upgrade_status()["ptyd_unverified"], true);
    assert!(m.request(Control::Upgrade).is_err());
    assert!(m.request(Control::Close { id: 1 }).is_err());
    std::thread::sleep(Duration::from_millis(200));
    assert!(got.lock().unwrap().is_empty(), "the unverified peer received {} bytes", got.lock().unwrap().len());
}

/// Control for (a): the same stand-in with an accepting verifier is linked and receives the hello.
#[test]
fn handoff_link_verifies_ptyd_peer_a_control_accepted_peer_links() {
    let (sock, got, _dir) = fake_ptyd("ac", true);
    let m = muyad::Muyad::offline(&sock, "test");
    m.set_ptyd_verifier(Box::new(|s| muya_peer::verify(s, &[muya_peer::PTYD_ID], None)));
    m.ensure_link().unwrap();
    assert!(m.is_linked() && !m.ptyd_unverified());
    assert_eq!(m.upgrade_status()["ptyd_unverified"], false);
    assert!(!got.lock().unwrap().is_empty());
}

/// (b) file gone, kernel-valid, cdhash in the compiled ledger (the released 5.0.12 ptyd) -> the link succeeds.
#[test]
fn handoff_link_verifies_ptyd_peer_b_ledger_cdhash_accepted() {
    assert_eq!(link_with("b", true, facts(true, true, kernel(true, Some(ledger_hash("5.0.12")))), None), (true, true));
    assert_eq!(link_with("b2", true, facts(true, true, kernel(true, Some(ledger_hash("5.0.0")))), Some([0; 20])), (true, true));
}

/// (c) the cdhash equals the sibling binary's statically validated cdhash -> the link succeeds.
#[test]
fn handoff_link_verifies_ptyd_peer_c_sibling_cdhash_accepted() {
    let sibling = [0x5a; 20];
    assert!(!handoff_policy::ledger().contains(&sibling));
    assert_eq!(link_with("c", true, facts(true, true, kernel(true, Some(sibling))), Some(sibling)), (true, true));
}

/// (d) kernel-valid, right identifier (and team), cdhash in neither set -> refused, and the peer hears nothing.
#[test]
fn handoff_link_verifies_ptyd_peer_d_strings_alone_refused() {
    assert_eq!(link_with("d", true, facts(true, true, kernel(true, Some([0x42; 20]))), Some([0x5a; 20])), (false, false));
    assert_eq!(link_with("d2", true, facts(true, true, kernel(true, None)), Some([0x5a; 20])), (false, false));
}

/// (e) the kernel reports the process not valid -> refused, even with a ledger cdhash.
#[test]
fn handoff_link_verifies_ptyd_peer_e_invalid_refused() {
    let h = ledger_hash("5.0.12");
    assert_eq!(link_with("e", true, facts(true, true, kernel(false, Some(h))), Some(h)), (false, false));
}

/// The fallback is only for a gone file: a peer whose file is present, another user's peer, or any peer of an
/// unanchored build is refused when the primary check failed, even with a ledger cdhash.
#[test]
fn handoff_link_verifies_ptyd_peer_fallback_needs_gone_file_same_user_and_anchor() {
    let ok = kernel(true, Some(ledger_hash("5.0.12")));
    assert_eq!(link_with("p", true, facts(true, false, ok.clone()), None), (false, false), "file present");
    assert_eq!(link_with("u", true, facts(false, true, ok.clone()), None), (false, false), "another user");
    assert_eq!(link_with("n", false, facts(true, true, ok), None), (false, false), "unanchored build");
}

/// (f) a build without a Team ID behaves as today: the default check accepts a same-user peer and links.
#[test]
fn handoff_link_verifies_ptyd_peer_f_unsigned_build_as_today() {
    if muya_peer::own_team().is_some() {
        return; // only meaningful for an unsigned (development) build
    }
    let (sock, _, _dir) = fake_ptyd("f", true);
    let m = muyad::Muyad::offline(&sock, "test");
    m.ensure_link().unwrap();
    assert!(m.is_linked() && !m.ptyd_unverified());
    assert!(handoff_policy::sibling_cdhash().is_none(), "no Team ID: no statically validated sibling");
}

/// (g) the compiled ledger holds the cdhash of the released 5.0.12 ptyd (fixture taken from the release artifact) and
/// one entry per published Muya 5 release (git tags `v5.*`), and those that were given out without a public release.
#[test]
fn handoff_link_verifies_ptyd_peer_g_ledger() {
    let fixture = include_str!("fixtures/ptyd-5.0.12.cdhash").trim();
    assert_eq!(muya_proto::hex(&ledger_hash("5.0.12")), fixture);
    let entries = handoff_policy::ledger_entries();
    let mut versions: Vec<&str> = entries.iter().map(|(v, _)| v.as_str()).collect();
    let n = versions.len();
    versions.sort();
    versions.dedup();
    assert_eq!(versions.len(), n, "a version listed twice");
    let hashes: std::collections::BTreeSet<_> = entries.iter().map(|(_, h)| *h).collect();
    assert_eq!(hashes.len(), n, "two releases with one cdhash");
    let tags = std::process::Command::new("git").args(["tag", "-l", "v5.*"]).current_dir(env!("CARGO_MANIFEST_DIR")).output().expect("git");
    assert!(tags.status.success(), "git tag -l failed");
    let mut published: Vec<String> = String::from_utf8_lossy(&tags.stdout).lines().filter_map(|t| t.trim().strip_prefix('v')).filter(|v| v.split('.').all(|p| p.parse::<u32>().is_ok())).map(str::to_owned).collect();
    assert!(!published.is_empty(), "no v5.* tags: fetch tags before running this release check");
    // Installed on Macs, never published here.
    for given_out in ["5.0.33"] {
        assert!(!published.iter().any(|v| v == given_out), "{given_out} is published now: take it out of this list");
        published.push(given_out.to_owned());
    }
    published.sort();
    let mut listed: Vec<String> = versions.iter().map(|v| v.to_string()).collect();
    listed.sort();
    assert_eq!(listed, published, "the ledger must have exactly one entry per published release");
}
