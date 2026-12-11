//! PRD folder-access, muyad half: `folder_access.probe` against a fake ptyd of a chosen minor and an injected prober.
//! No test lists a real folder: the muyad leg uses an injected prober and the default is proven inert.

use muya_proto::{Control, Decoder, Frame};
use muyad::rpc::Rpc;
use muyad::rpc_bridge::Caller;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct FakePtyd {
    sock: PathBuf,
    dir: PathBuf,
    /// Every control frame muyad sent after the hello.
    got: Arc<Mutex<Vec<Control>>>,
    /// Opening it makes the fake answer a pending probe with its result frame.
    release: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for FakePtyd {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A ptyd that welcomes with `minor`, lists no sessions, answers `FolderProbe` with `Ok` and, once released, with a
/// `FolderProbeResult` carrying `status`.
fn fake_ptyd(tag: &str, minor: u16, status: &'static str) -> FakePtyd {
    use std::sync::atomic::AtomicU32;
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(format!("/tmp/mfa-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("p.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let (g, r) = (got.clone(), release.clone());
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { return };
            let (g, r) = (g.clone(), r.clone());
            std::thread::spawn(move || {
                let writer = Arc::new(Mutex::new(s.try_clone().unwrap()));
                let send = move |w: &Arc<Mutex<UnixStream>>, c: Control| {
                    let _ = w.lock().unwrap().write_all(&Frame::Control(c).encode());
                };
                let (mut dec, mut buf, mut hello) = (Decoder::default(), [0u8; 65536], false);
                loop {
                    let n = match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    dec.push(&buf[..n]);
                    while let Ok(Some(f)) = dec.next_frame() {
                        let Frame::Control(c) = f else { continue };
                        if !hello {
                            hello = true;
                            send(&writer, Control::Welcome { major: 1, minor, server_build: "fake".into() });
                            continue;
                        }
                        g.lock().unwrap().push(c.clone());
                        match c {
                            Control::List => send(&writer, Control::Sessions { sessions: vec![] }),
                            Control::FolderProbe { folder } => {
                                send(&writer, Control::Ok);
                                let (w, r) = (writer.clone(), r.clone());
                                std::thread::spawn(move || {
                                    let mut open = r.0.lock().unwrap();
                                    while !*open {
                                        open = r.1.wait(open).unwrap();
                                    }
                                    drop(open);
                                    let c = Control::FolderProbeResult { folder, status: status.into(), bundle_id: "com.staunch.muya.ptyd".into() };
                                    let _ = w.lock().unwrap().write_all(&Frame::Control(c).encode());
                                });
                            }
                            _ => {}
                        }
                    }
                }
            });
        }
    });
    FakePtyd { sock, dir, got, release }
}

impl FakePtyd {
    fn release(&self) {
        *self.release.0.lock().unwrap() = true;
        self.release.1.notify_all();
    }
    fn probes_seen(&self) -> usize {
        self.got.lock().unwrap().iter().filter(|c| matches!(c, Control::FolderProbe { .. })).count()
    }
}

fn home() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let h = PathBuf::from(format!("/tmp/mfa-home-{}", std::process::id()));
        std::fs::create_dir_all(&h).unwrap();
        // SAFETY: the first thing every test here does, before any thread of ours reads the environment.
        unsafe { std::env::set_var("HOME", &h) };
    });
}

fn linked(p: &FakePtyd) -> (Arc<muyad::Muyad>, Arc<Rpc>) {
    home();
    let m = muyad::Muyad::offline(&p.sock, "test");
    m.set_ptyd_verifier(Box::new(|s| muya_peer::verify(s, &[muya_peer::PTYD_ID], None)));
    m.ensure_link().unwrap();
    let rpc = Arc::new(Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)));
    (m, rpc)
}

fn call(rpc: &Rpc, caller: Caller, params: Value) -> Result<Value, String> {
    rpc.call_as(caller, "folder_access.probe", &params.to_string(), &AtomicBool::new(false))
}

fn counting(status: muya_peer::folder_probe::ProbeStatus) -> (muya_peer::folder_probe::ProbeFn, Arc<AtomicUsize>) {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    (Arc::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        status
    }), n)
}

/// AC25: the ptyd leg. `folder_access.probe` is answered by the result frame, a `List` is served meanwhile and gets
/// its own reply (the frame never enters `replies`); the muyad leg answers from the injected prober without a frame.
#[test]
fn folder_probe_rpc_completes_on_the_result_frame_and_never_swallows_a_later_reply() {
    let p = fake_ptyd("ac25", 5, "denied");
    let (m, rpc) = linked(&p);
    let (prober, calls) = counting(muya_peer::folder_probe::ProbeStatus::Granted);
    m.set_folder_prober(prober, Duration::from_secs(30));
    let r2 = rpc.clone();
    let pending = std::thread::spawn(move || call(&r2, Caller::Operator, json!({ "folder": "documents", "process": "ptyd" })));
    let end = Instant::now() + Duration::from_secs(5);
    while p.probes_seen() == 0 {
        assert!(Instant::now() < end, "no FolderProbe reached ptyd");
        std::thread::sleep(Duration::from_millis(10));
    }
    let t = Instant::now();
    assert!(matches!(m.request(Control::List), Ok(Control::Sessions { .. })));
    assert!(t.elapsed() < Duration::from_secs(1));
    assert!(!pending.is_finished(), "the RPC finished before the result frame");
    // The muyad leg is independent: its own prober, no frame to ptyd.
    let before = p.probes_seen();
    let own = call(&rpc, Caller::Operator, json!({ "folder": "desktop", "process": "muyad" })).unwrap();
    assert_eq!((own["process"].as_str(), own["status"].as_str()), (Some("muyad"), Some("granted")));
    assert_eq!(own["bundle_id"], "com.staunch.muya.muyad");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(p.probes_seen(), before, "the muyad leg sent a frame to ptyd");
    p.release();
    let out = pending.join().unwrap().unwrap();
    assert_eq!(out, json!({ "process": "ptyd", "status": "denied", "bundle_id": "com.staunch.muya.ptyd" }));
    assert!(matches!(m.request(Control::List), Ok(Control::Sessions { .. })), "a reply was swallowed");
}

/// AC6: a ptyd that announced minor 4 -> `unavailable`, and no probe frame is sent.
#[test]
fn a_ptyd_below_minor_5_is_unavailable_and_gets_no_frame() {
    let p = fake_ptyd("ac6", 4, "granted");
    let (_m, rpc) = linked(&p);
    let out = call(&rpc, Caller::Operator, json!({ "folder": "documents", "process": "ptyd" })).unwrap();
    assert_eq!(out["status"], "unavailable");
    assert_eq!(out["process"], "ptyd");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(p.probes_seen(), 0);
}

/// AC5 + AC26 (muyad side): bad folder or process -> BadRequest; a non-app caller is refused before any frame.
#[test]
fn folder_probe_rpc_validates_input_and_is_app_only() {
    let p = fake_ptyd("ac5", 5, "granted");
    let (_m, rpc) = linked(&p);
    for bad in [
        json!({ "folder": "Documents", "process": "ptyd" }),
        json!({ "folder": "../etc", "process": "muyad" }),
        json!({ "process": "ptyd" }),
        json!({ "folder": "documents", "process": "app" }),
        json!({ "folder": "documents" }),
    ] {
        let e = call(&rpc, Caller::Operator, bad.clone()).unwrap_err();
        assert!(e.starts_with("BadRequest:"), "{bad}: {e}");
    }
    let e = call(&rpc, Caller::Agent, json!({ "folder": "documents", "process": "ptyd" })).unwrap_err();
    assert_eq!(e, "BadRequest: folder_access.probe is app-only");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(p.probes_seen(), 0, "a refused call reached ptyd");
}

/// AC27 (muyad side): the default prober of a test build lists nothing even with the real HOME; an injected one is called.
#[test]
fn the_default_prober_is_inert_in_a_test_build_and_an_injected_one_is_called() {
    let n = Arc::new(AtomicUsize::new(0));
    let c = n.clone();
    let list: muya_peer::folder_probe::Lister = Arc::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let default = muyad::folder_access::default_prober_with(list);
    for f in muya_proto::PROBE_FOLDERS {
        assert_eq!(default(f), muya_peer::folder_probe::ProbeStatus::Skipped);
    }
    assert_eq!(n.load(Ordering::SeqCst), 0);
    let p = fake_ptyd("ac27", 5, "granted");
    let (_m, rpc) = linked(&p);
    let out = call(&rpc, Caller::Operator, json!({ "folder": "downloads", "process": "muyad" })).unwrap();
    assert_eq!(out["status"], "skipped");
    assert_eq!(out["bundle_id"], "com.staunch.muya.muyad");
}
