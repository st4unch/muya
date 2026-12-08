//! Security review L6 / L7: status answers on an unverified ptyd socket. `cargo test -p muyad --test status_probe`.
//! L7: `upgrade.status` (any accepted caller) re-verifies the socket's process no faster than the O4 backoff.
//! L6: once nothing listens on ptyd's socket, `ptyd_unverified` no longer claims an unverified peer.

mod common;

use common::App;
use muyad::rpc_bridge::Caller;
use std::os::unix::net::UnixListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A listener on ptyd's socket that only accepts (the impostor); muyad sends it nothing.
fn impostor(tag: &str) -> (std::path::PathBuf, UnixListener, Dir) {
    let dir = std::path::PathBuf::from(format!("/tmp/msp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("p.sock");
    let l = UnixListener::bind(&sock).unwrap();
    let a = l.try_clone().unwrap();
    std::thread::spawn(move || for _ in a.incoming() {});
    (sock, l, Dir(dir))
}

/// A muyad whose ptyd verifier refuses and counts; wired with the real rpc, as `main.rs` does.
fn refusing_muyad(sock: &std::path::Path) -> (Arc<muyad::Muyad>, Arc<AtomicUsize>) {
    let m = muyad::Muyad::offline(sock, "test");
    m.set_claude_ids(|_| Default::default());
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    m.set_ptyd_verifier(Box::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Err("injected refusal".into())
    }));
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    (m, n)
}

#[test]
fn status_probe_l7_upgrade_status_is_backed_off_after_an_unverified_verdict() {
    let (sock, _l, _d) = impostor("l7");
    let (m, verifies) = refusing_muyad(&sock);
    let mut agent = App::connect_as(&m, muya_proto::PROTO_MINOR, Caller::Agent);
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    let base = verifies.load(Ordering::SeqCst);
    let t0 = Instant::now();
    for i in 0..30 {
        let who = if i % 2 == 0 { &mut agent } else { &mut app };
        let st = who.rpc("upgrade.status", "{}").unwrap();
        assert_eq!((st["ptyd_linked"].as_bool(), st["ptyd_unverified"].as_bool()), (Some(false), Some(true)), "{st}");
    }
    let burst = verifies.load(Ordering::SeqCst) - base;
    assert!(t0.elapsed() < Duration::from_millis(900), "the burst outlived the first backoff window: {:?}", t0.elapsed());
    assert_eq!(burst, 1, "30 status calls from two callers verified the socket's process {burst} times");
    // The window ends: one more verification, then the next window is longer (1 s, 2 s, ... 30 s).
    std::thread::sleep(muyad::UNVERIFIED_RETRY_FIRST + Duration::from_millis(150));
    agent.rpc("upgrade.status", "{}").unwrap();
    agent.rpc("upgrade.status", "{}").unwrap();
    assert_eq!(verifies.load(Ordering::SeqCst) - base, 2, "one retry per window");
    std::thread::sleep(muyad::UNVERIFIED_RETRY_FIRST + Duration::from_millis(150));
    agent.rpc("upgrade.status", "{}").unwrap();
    assert_eq!(verifies.load(Ordering::SeqCst) - base, 2, "the second window is doubled");
    // Concurrent callers never queue a second verification behind a running one.
    let before = verifies.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_secs(1));
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let m = m.clone();
            std::thread::spawn(move || {
                let mut a = App::connect_as(&m, muya_proto::PROTO_MINOR, Caller::Agent);
                for _ in 0..5 {
                    a.rpc("upgrade.status", "{}").unwrap();
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert!(verifies.load(Ordering::SeqCst) - before <= 1, "40 concurrent calls verified {} times", verifies.load(Ordering::SeqCst) - before);
    assert!(!m.is_linked());
}

/// A stand-in ptyd that answers `Hello` only after `delay` (a link in progress), then `List` with no sessions.
fn slow_ptyd(tag: &str, delay: Duration) -> (std::path::PathBuf, Dir) {
    use muya_proto::{Control, Decoder, Frame};
    use std::io::{Read, Write};
    let dir = std::path::PathBuf::from(format!("/tmp/msp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("p.sock");
    let l = UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let (mut w, mut r) = (s.try_clone().unwrap(), s);
                let (mut dec, mut buf) = (Decoder::default(), [0u8; 4096]);
                while let Ok(n) = r.read(&mut buf) {
                    if n == 0 {
                        return;
                    }
                    dec.push(&buf[..n]);
                    while let Ok(Some(Frame::Control(c))) = dec.next_frame() {
                        let reply = match c {
                            Control::Hello { .. } => {
                                std::thread::sleep(delay);
                                Control::Welcome { major: muya_proto::PROTO_MAJOR, minor: muya_proto::PROTO_MINOR, server_build: "slow".into() }
                            }
                            Control::List => Control::Sessions { sessions: vec![] },
                            _ => Control::Ok,
                        };
                        let _ = w.write_all(&Frame::Control(reply).encode());
                    }
                }
            });
        }
    });
    (sock, Dir(dir))
}

/// A `List` arriving while a status call is linking waits for that link (base behaviour), never an empty early answer.
#[test]
fn status_probe_list_during_a_running_link_answers_after_it() {
    // The link is not up while the peer is being verified (a signed build validates its sibling ptyd here).
    let (sock, _d) = slow_ptyd("list", Duration::ZERO);
    let m = muyad::Muyad::offline(&sock, "test");
    m.set_claude_ids(|_| Default::default());
    m.set_ptyd_verifier(Box::new(|s| {
        std::thread::sleep(Duration::from_millis(800));
        muya_peer::verify(s, &[muya_peer::PTYD_ID], None)
    }));
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    let m2 = m.clone();
    let status = std::thread::spawn(move || App::connect_as(&m2, muya_proto::PROTO_MINOR, Caller::Agent).rpc("upgrade.status", "{}").unwrap());
    let mut app = App::connect(&m, muya_proto::PROTO_MINOR);
    std::thread::sleep(Duration::from_millis(250));
    assert!(!m.is_linked(), "setup: the status call is still linking");
    app.send(muya_proto::Control::List);
    let got = app.control(Duration::from_secs(10), |c| matches!(c, muya_proto::Control::Sessions { .. }).then_some(()));
    assert!(got.is_some(), "List answered");
    assert!(m.is_linked(), "List answered before the running link finished");
    assert_eq!(status.join().unwrap()["ptyd_linked"], true);
}

#[test]
fn status_probe_l6_unverified_clears_once_nothing_listens() {
    let (sock, l, d) = impostor("l6");
    let (m, _) = refusing_muyad(&sock);
    assert!(muyad::is_ptyd_unverified(&m.ensure_link().unwrap_err()));
    assert_eq!(m.upgrade_status()["ptyd_unverified"], true);
    // The impostor leaves; its socket file goes with it, as launchd's ptyd would remove it.
    drop(l);
    std::fs::remove_file(&sock).unwrap();
    let e = m.ensure_link().unwrap_err();
    assert!(muyad::is_ptyd_unavailable(&e), "{e}");
    assert_eq!(m.upgrade_status()["ptyd_unverified"], false, "nothing listens: no unverified peer to report");
    // A stale socket file nobody listens on is the same.
    let l2 = UnixListener::bind(&sock).unwrap();
    assert!(muyad::is_ptyd_unverified(&m.ensure_link().unwrap_err()));
    drop(l2);
    let e = m.ensure_link().unwrap_err();
    assert!(muyad::is_ptyd_unavailable(&e), "{e} {:?}", std::os::unix::net::UnixStream::connect(&sock).map(|_| ()));
    assert_eq!(m.upgrade_status()["ptyd_unverified"], false);
    drop(d);
}

/// L6 through the rpc: the status probe's backoff delays the clear by at most one window.
#[test]
fn status_probe_l6_via_upgrade_status_clears_within_one_window() {
    let (sock, l, d) = impostor("l6rpc");
    let (m, _) = refusing_muyad(&sock);
    let mut app = App::connect_as(&m, muya_proto::PROTO_MINOR, Caller::Agent);
    assert_eq!(app.rpc("upgrade.status", "{}").unwrap()["ptyd_unverified"], true);
    drop(l);
    std::fs::remove_file(&sock).unwrap();
    std::thread::sleep(muyad::UNVERIFIED_RETRY_FIRST + Duration::from_millis(150));
    let st = app.rpc("upgrade.status", "{}").unwrap();
    assert_eq!((st["ptyd_unverified"].as_bool(), st["ptyd_linked"].as_bool()), (Some(false), Some(false)), "{st}");
    drop(d);
}
