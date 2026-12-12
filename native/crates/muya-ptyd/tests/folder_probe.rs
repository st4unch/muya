//! PRD folder-access, daemon half: the probe request answers at once, the result arrives later as an unsolicited
//! frame, only to the requester, and a blocked listing never stalls the daemon. No test lists a real folder: every
//! prober here is injected, and the default is proven inert.
mod common;

use common::{Conn, InProc};
use muya_peer::folder_probe::{ProbeFn, ProbeStatus};
use muya_proto::{Control, ErrorCode, Frame, Role};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

type Gate = Arc<(Mutex<bool>, Condvar)>;

/// A prober that blocks until the gate opens, then answers `status`; counts its calls.
fn blocking(status: ProbeStatus) -> (ProbeFn, Gate, Arc<AtomicUsize>) {
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let (g, c) = (gate.clone(), calls.clone());
    let f: ProbeFn = Arc::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        let mut open = g.0.lock().unwrap();
        while !*open {
            open = g.1.wait(open).unwrap();
        }
        status
    });
    (f, gate, calls)
}

fn release(g: &Gate) {
    *g.0.lock().unwrap() = true;
    g.1.notify_all();
}

fn probe(folder: &str) -> Control {
    Control::FolderProbe { folder: folder.into() }
}

fn result(c: &mut Conn, within: Duration) -> Option<(String, String, String)> {
    match c.try_control(within) {
        Some(Control::FolderProbeResult { folder, status, bundle_id }) => Some((folder, status, bundle_id)),
        Some(other) => panic!("{other:?}"),
        None => None,
    }
}

fn client_as(p: &InProc, role: Role, minor: u16) -> Conn {
    let (a, b) = UnixStream::pair().unwrap();
    let d = p.d.clone();
    std::thread::spawn(move || d.serve(b));
    let mut c = Conn::over(a);
    c.send(Frame::Control(Control::Hello { major: 1, minor, role, build: "test".into() }));
    assert!(matches!(c.control(), Control::Welcome { .. }));
    c
}

/// AC2: a blocked probe does not stall the daemon; the result follows the release.
#[test]
fn blocked_probe_keeps_the_daemon_responsive_and_the_result_follows_the_release() {
    let p = InProc::new("fp-block");
    let (f, gate, calls) = blocking(ProbeStatus::Granted);
    p.d.set_folder_prober(f, Duration::from_secs(30));
    let mut c = p.client();
    assert!(matches!(c.request(probe("documents")), Control::Ok));
    let t = Instant::now();
    assert!(matches!(c.request(Control::List), Control::Sessions { .. }));
    assert!(t.elapsed() < Duration::from_secs(1), "List took {:?}", t.elapsed());
    assert!(result(&mut c, Duration::from_millis(300)).is_none(), "no result before the release");
    release(&gate);
    let (folder, status, bundle) = result(&mut c, Duration::from_secs(5)).expect("result after release");
    assert_eq!((folder.as_str(), status.as_str()), ("documents", "granted"));
    assert_eq!(bundle, "com.staunch.muya.ptyd");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// Idempotent per folder: asking again while pending yields one result frame; a different folder is its own probe.
#[test]
fn a_repeated_request_for_a_pending_folder_gets_one_result() {
    let p = InProc::new("fp-idem");
    let (f, gate, calls) = blocking(ProbeStatus::Denied);
    p.d.set_folder_prober(f, Duration::from_secs(30));
    let mut c = p.client();
    assert!(matches!(c.request(probe("desktop")), Control::Ok));
    assert!(matches!(c.request(probe("desktop")), Control::Ok));
    release(&gate);
    assert_eq!(result(&mut c, Duration::from_secs(5)).unwrap().1, "denied");
    assert!(result(&mut c, Duration::from_millis(400)).is_none(), "a second frame for the same request");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// AC20: Upgrade and Handoff first send `interrupted` for the pending probe, then act.
#[test]
fn upgrade_and_handoff_interrupt_a_pending_probe_first() {
    let p = InProc::new("fp-upg");
    let (f, gate, _) = blocking(ProbeStatus::Granted);
    p.d.set_folder_prober(f, Duration::from_secs(60));
    let mut c = p.client();
    assert!(matches!(c.request(probe("downloads")), Control::Ok));
    c.send(Frame::Control(Control::Upgrade));
    assert_eq!(result(&mut c, Duration::from_secs(5)).expect("interrupted first").1, "interrupted");
    assert!(matches!(c.control(), Control::Upgrading { .. }));
    release(&gate);
    assert!(result(&mut c, Duration::from_millis(400)).is_none(), "the late answer must not produce a second frame");

    let p = InProc::new("fp-hand");
    let (f, gate, _) = blocking(ProbeStatus::Granted);
    p.d.set_folder_prober(f, Duration::from_secs(60));
    let mut c = p.client();
    assert!(matches!(c.request(probe("documents")), Control::Ok));
    c.send(Frame::Control(Control::Handoff { exe: "/nonexistent/muya-ptyd".into(), cdhash: None }));
    assert_eq!(result(&mut c, Duration::from_secs(5)).expect("interrupted first").1, "interrupted");
    assert!(matches!(c.control(), Control::HandoffRefused { .. }));
    release(&gate);
}

/// AC24: the result goes only to the requesting connection; a 1.4 connection gets none and cannot request one.
#[test]
fn the_result_goes_only_to_the_requester_and_never_to_a_1_4_connection() {
    let p = InProc::new("fp-route");
    let (f, gate, _) = blocking(ProbeStatus::Granted);
    p.d.set_folder_prober(f, Duration::from_secs(30));
    let mut new = client_as(&p, Role::Muyad, 5);
    let mut old = client_as(&p, Role::Muyad, 4);
    match old.request(probe("documents")) {
        Control::Error { code: ErrorCode::BadRequest, .. } => {}
        other => panic!("{other:?}"),
    }
    assert!(matches!(new.request(probe("documents")), Control::Ok));
    release(&gate);
    assert_eq!(result(&mut new, Duration::from_secs(5)).unwrap().1, "granted");
    assert!(result(&mut new, Duration::from_millis(300)).is_none(), "exactly one frame");
    assert!(old.try_control(Duration::from_millis(300)).is_none(), "the 1.4 connection got a frame");
    assert!(matches!(old.request(Control::List), Control::Sessions { .. }));
}

/// AC5 + AC26 (ptyd side): only the three names, only role Muyad.
#[test]
fn unknown_folders_and_the_muyactl_role_are_refused() {
    let p = InProc::new("fp-bad");
    let (f, _gate, calls) = blocking(ProbeStatus::Granted);
    p.d.set_folder_prober(f, Duration::from_secs(30));
    let mut c = p.client();
    for bad in ["", "Documents", "library", "../etc", "documents/x"] {
        assert!(matches!(c.request(probe(bad)), Control::Error { code: ErrorCode::BadRequest, .. }), "{bad}");
    }
    let mut ctl = client_as(&p, Role::Muyactl, 5);
    assert!(matches!(ctl.request(probe("documents")), Control::Error { code: ErrorCode::BadRequest, .. }));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(calls.load(Ordering::SeqCst), 0, "a refused request reached the prober");
}

/// AC27: the default prober of a test build lists nothing even with the real HOME; an injected one is called.
#[test]
fn the_default_prober_is_inert_in_a_test_build_and_an_injected_one_is_called() {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let counting: muya_peer::folder_probe::Lister = Arc::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let default = muya_ptyd::default_prober_with(counting);
    for f in muya_proto::PROBE_FOLDERS {
        assert_eq!(default(f), ProbeStatus::Skipped);
    }
    assert_eq!(n.load(Ordering::SeqCst), 0);
    // The daemon's own default (no injection) answers skipped over the wire, real HOME or not.
    let p = InProc::new("fp-default");
    let mut c = p.client();
    assert!(matches!(c.request(probe("documents")), Control::Ok));
    assert_eq!(result(&mut c, Duration::from_secs(5)).unwrap().1, "skipped");
    // Injected: called exactly once.
    let (f, gate, calls) = blocking(ProbeStatus::Missing);
    p.d.set_folder_prober(f, Duration::from_secs(30));
    assert!(matches!(c.request(probe("documents")), Control::Ok));
    release(&gate);
    assert_eq!(result(&mut c, Duration::from_secs(5)).unwrap().1, "missing");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
