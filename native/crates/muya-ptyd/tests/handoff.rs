//! PRD update-keeps-sessions, Phase 1: the ptyd handoff writer, probe/verify and resume (AC6, AC8 a-g, AC14, AC52).
//! `cargo test -p muya-ptyd handoff_` (the self dev-dependency builds the binary with the `test-hooks` feature).

mod common;

use common::*;
use muya_proto::{Control, HandoffRefusal};
use muya_ptyd::handoff::{self, Blob, BlobSession, ShmBlob};
use muya_ptyd::tracker::ModeTracker;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

/// A scripted or freshly copied probe child can miss the 2 s window on a loaded machine (macOS serializes a new file's first
/// launch); a test that needs the answer asks again, up to 4 times, on exactly that timeout. The hang test asserts the 2 s limit.
fn handoff_when_probe_answers(c: &mut Conn, exe: &str, cdhash: Option<String>) -> (Control, Duration) {
    for _ in 0..3 {
        let t = Instant::now();
        let reply = c.request(Control::Handoff { exe: exe.into(), cdhash: cdhash.clone() });
        let slow = matches!(&reply, Control::HandoffRefused { reason: HandoffRefusal::ProbeFailed, detail } if detail.starts_with("no answer within"));
        if !slow {
            return (reply, t.elapsed());
        }
    }
    let t = Instant::now();
    (c.request(Control::Handoff { exe: exe.into(), cdhash }), t.elapsed())
}

fn uuid(n: u8) -> String {
    muya_proto::uuid_v4_from([n; 16])
}

fn sample_blob(writer_pid: i32) -> Blob {
    let mut tracker = ModeTracker::default();
    tracker.feed(b"\x1b[?2004h\x1b[?25l\x1b[");
    Blob {
        schema: 1,
        writer_pid,
        cdhash: Some([9; 20]),
        listener_fd: 4,
        socket_path: "/tmp/x.sock".into(),
        next_id: 12,
        build: "0.1.0+5.0.13".into(),
        sessions: vec![
            BlobSession {
                id: 3,
                pid: 777,
                master_fd: 5,
                cols: 132,
                rows: 43,
                exited: None,
                uuid: Some(uuid(1)),
                cwd: "/srv/work/ş p".into(),
                ring_start: 1 << 33,
                ring: (0..5000u32).map(|i| i as u8).collect(),
                tracker,
            },
            BlobSession {
                id: 11,
                pid: 778,
                master_fd: 6,
                cols: 80,
                rows: 24,
                exited: Some(130),
                uuid: None,
                cwd: String::new(),
                ring_start: 0,
                ring: vec![],
                tracker: ModeTracker::default(),
            },
        ],
    }
}

fn verify_child(bytes: &[u8]) -> handoff::ChildRun {
    let shm = ShmBlob::create(bytes).unwrap();
    let pin = muya_peer::static_cdhash(Path::new(BIN), muya_peer::PTYD_ID, None).unwrap();
    handoff::run_child(BIN, &["--handoff-verify", "3"], Some(shm.fd()), handoff::VERIFY_TIMEOUT, Some(&pin)).unwrap()
}

/// AC8 (a): schema 1 round trip, in process and through the real `--handoff-verify` child.
#[test]
fn handoff_blob_round_trips_schema_1() {
    let blob = sample_blob(4242);
    let bytes = handoff::encode(&blob, 1);
    assert_eq!(handoff::decode(&bytes, bytes.len()).unwrap(), blob);
    // The mapping is page-rounded: the exact length in the header bounds the blob, not the mapping.
    let shm = ShmBlob::create(&bytes).unwrap();
    assert_eq!(handoff::read_fd(shm.fd()).unwrap(), blob);
    let run = verify_child(&bytes);
    assert_eq!(run.status, Some(0), "{}", run.output);
    let own = muya_peer::static_cdhash(Path::new(BIN), muya_peer::PTYD_ID, None).unwrap();
    assert_eq!(handoff::parse_verify(&run.output), Some((1, 2, Some(own))), "{}", run.output);
}

/// AC8 (b), reader half: a blob of a schema this binary does not read is refused with a non-zero exit.
#[test]
fn handoff_verify_refuses_an_unknown_higher_schema() {
    let bytes = handoff::encode(&sample_blob(1), handoff::SCHEMA_MAX + 1);
    let run = verify_child(&bytes);
    assert_ne!(run.status, Some(0), "{}", run.output);
    assert!(run.output.contains("schema"), "{}", run.output);
}

/// AC8 (f): a declared length beyond the mapping, or a wrong checksum, is refused by `--handoff-verify`.
#[test]
fn handoff_verify_refuses_bad_length_and_checksum() {
    let good = handoff::encode(&sample_blob(1), 1);
    let mut long = good.clone();
    long[16..24].copy_from_slice(&(1u64 << 40).to_be_bytes());
    let mut sum = good.clone();
    let last = sum.len() - 1;
    sum[last] ^= 1;
    let mut body = good.clone();
    body[handoff::HEADER_LEN + 2] ^= 0x40;
    for (name, bytes) in [("length", &long), ("checksum", &sum), ("body", &body)] {
        let run = verify_child(bytes);
        assert_ne!(run.status, Some(0), "{name}: {}", run.output);
        assert!(run.output.contains("muya-handoff refused"), "{name}: {}", run.output);
    }
    // Control: the unmodified blob verifies.
    assert_eq!(verify_child(&good).status, Some(0));
}

/// AC14 (unit part): the carrier has no name on disk or in the shared-memory namespace once created.
#[test]
fn handoff_object_is_unlinked_at_once() {
    let shm = ShmBlob::create(b"terminal output").unwrap();
    let name = std::ffi::CString::new(shm.name.clone()).unwrap();
    let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDONLY, 0 as libc::c_uint) };
    assert_eq!(fd, -1, "{} is still reachable by name", shm.name);
    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ENOENT));
    assert!(shm.name.len() <= 31);
}

/// M4: the name is 88 random bits and nothing a local process can predict (no pid), within PSHMNAMLEN.
#[test]
fn handoff_object_name_is_88_random_bits() {
    let names: Vec<String> = (0..4).map(|_| ShmBlob::create(b"x").unwrap().name.clone()).collect();
    for n in &names {
        let rnd = n.strip_prefix("/muya-ho-").unwrap_or_else(|| panic!("{n}"));
        assert_eq!(rnd.len(), 22, "{n}");
        assert!(rnd.bytes().all(|b| b.is_ascii_hexdigit()), "{n}");
        assert!(!n.contains(&std::process::id().to_string()), "{n} carries the pid");
        assert_eq!(n.len(), 31, "{n}");
    }
    let unique: std::collections::BTreeSet<_> = names.iter().collect();
    assert_eq!(unique.len(), names.len());
}

/// M1: the descriptor the verify child and the new image get cannot rewrite the blob that was verified.
#[test]
fn handoff_blob_descriptor_is_read_only() {
    let shm = ShmBlob::create(b"terminal output").unwrap();
    assert_eq!(unsafe { libc::fcntl(shm.fd(), libc::F_GETFL) } & libc::O_ACCMODE, libc::O_RDONLY);
    let map = unsafe { libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, shm.fd(), 0) };
    assert_eq!(map, libc::MAP_FAILED, "a writable shared mapping of the blob was granted");
    let map = unsafe { libc::mmap(std::ptr::null_mut(), 15, libc::PROT_READ, libc::MAP_SHARED, shm.fd(), 0) };
    assert_ne!(map, libc::MAP_FAILED);
    assert_eq!(unsafe { std::slice::from_raw_parts(map.cast::<u8>(), 15) }, b"terminal output");
    unsafe { libc::munmap(map, 15) };
}

/// AC52: a checked-in fixture exists and still reads for every schema this build reads; a new schema without a
/// fixture fails here.
#[test]
fn handoff_corpus_reads_every_released_schema() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/handoff-corpus");
    for schema in handoff::SCHEMA_MIN..=handoff::SCHEMA_MAX {
        let path = dir.join(format!("schema-{schema}.bin"));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e} (every schema needs a fixture)", path.display()));
        let blob = handoff::decode(&bytes, bytes.len()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(blob.schema, schema);
        if schema == 1 {
            assert_eq!(blob, sample_blob(4242), "the schema-1 fixture decodes to the frozen sample");
        }
    }
    let extra = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with("schema-")).count();
    assert_eq!(extra as u16, handoff::SCHEMA_MAX - handoff::SCHEMA_MIN + 1, "a fixture for a schema this build does not read");
}

/// Regenerates the schema-1 fixture only with `MUYA_WRITE_HANDOFF_CORPUS=1`, so `--include-ignored` cannot
/// silently rewrite a released fixture.
#[test]
#[ignore]
fn handoff_write_corpus() {
    if std::env::var("MUYA_WRITE_HANDOFF_CORPUS").as_deref() != Ok("1") {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/handoff-corpus");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("schema-1.bin"), handoff::encode(&sample_blob(4242), 1)).unwrap();
}

/// AC52: a writer that knows schemas 1-2 writes 1 for a reader that probes 1-1, and that blob reads.
#[test]
fn handoff_writes_down_schema() {
    let chosen = handoff::choose_schema((1, 2), (1, 1)).unwrap();
    assert_eq!(chosen, 1);
    let bytes = handoff::encode(&sample_blob(1), chosen);
    assert_eq!(handoff::decode(&bytes, bytes.len()).unwrap().schema, 1);
    assert_eq!(handoff::choose_schema((2, 2), (1, 1)), None);
}

/// AC8 (b), writer half: when the verify child refuses the blob, the writer answers `VerifyFailed` and every session
/// is still listed and typeable.
#[test]
fn handoff_writer_answers_verify_failed_and_keeps_sessions() {
    let p = InProc::new("vf");
    p.d.set_handoff_hooks(muya_ptyd::HandoffHooks { force_schema: Some(handoff::SCHEMA_MAX + 1), ..Default::default() });
    let mut c = p.client();
    let (a, _) = c.spawn("exec cat", Some(uuid(1)));
    let (b, _) = c.spawn("exec cat", None);
    let before = c.list();
    match c.request(Control::Handoff { exe: BIN.into(), cdhash: None }) {
        Control::HandoffRefused { reason: HandoffRefusal::VerifyFailed, detail } => assert!(detail.contains("schema"), "{detail}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(c.list(), before);
    assert_typeable(&mut c, a, "after-vf-a");
    assert_typeable(&mut c, b, "after-vf-b");
}

/// AC8 (c): a failed exec call is retried 3 times, answered `ExecFailed` after `HandoffStarting`, and leaves every
/// session listed, typeable and with `FD_CLOEXEC` set again on its master. The same daemon can hand off again.
#[test]
fn handoff_failed_exec_is_retried_and_leaves_sessions_intact() {
    let p = InProc::new("ef");
    p.d.set_handoff_hooks(muya_ptyd::HandoffHooks { exec_path: Some("/nonexistent/muya-ptyd".into()), ..Default::default() });
    let mut c = p.client();
    let (a, _) = c.spawn("exec cat", Some(uuid(2)));
    let (b, _) = c.spawn("exec cat", Some(uuid(3)));
    let before = c.list();
    for round in 0..2 {
        c.send(muya_proto::Frame::Control(Control::Handoff { exe: BIN.into(), cdhash: None }));
        match c.control() {
            Control::HandoffStarting { sessions: 2, schema: 1 } => {}
            other => panic!("round {round}: {other:?}"),
        }
        let t = Instant::now();
        match c.control() {
            Control::HandoffRefused { reason: HandoffRefusal::ExecFailed, detail } => assert!(detail.contains("nonexistent"), "{detail}"),
            other => panic!("{other:?}"),
        }
        assert!(t.elapsed() >= handoff::EXEC_RETRY_GAP * (handoff::EXEC_TRIES - 1), "three tries take at least two gaps: {:?}", t.elapsed());
        for (id, fd) in p.d.master_fds() {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0, "session {id}: master fd {fd} lost FD_CLOEXEC ({flags})");
        }
        assert_eq!(c.list().iter().map(|s| (s.id, s.pid, s.uuid.clone())).collect::<Vec<_>>(), before.iter().map(|s| (s.id, s.pid, s.uuid.clone())).collect::<Vec<_>>());
        assert_typeable(&mut c, a, &format!("after-ef-{round}-a"));
        assert_typeable(&mut c, b, &format!("after-ef-{round}-b"));
    }
}

/// AC8 (g): a probe child that hangs is killed after 2 s (`ProbeFailed`), a verify child after 5 s (`VerifyFailed`);
/// every session stays listed and typeable.
#[test]
fn handoff_probe_and_verify_hangs_are_killed() {
    let p = InProc::new("hang");
    let mut c = p.client();
    let (a, _) = c.spawn("exec cat", None);
    let ids = |l: Vec<muya_proto::SessionInfo>| l.into_iter().map(|s| (s.id, s.pid, s.exited)).collect::<Vec<_>>();
    let before = ids(c.list());
    let hang_probe = script(&p.dir, "hang-probe", "exec sleep 60");
    let line = handoff::probe_line();
    let hang_verify = script(&p.dir, "hang-verify", &format!("case \"$1\" in --handoff-probe) echo '{line}';; *) exec sleep 60;; esac"));
    for (exe, reason, limit) in [(&hang_probe, HandoffRefusal::ProbeFailed, handoff::PROBE_TIMEOUT), (&hang_verify, HandoffRefusal::VerifyFailed, handoff::VERIFY_TIMEOUT)] {
        let (reply, took) = if reason == HandoffRefusal::VerifyFailed {
            handoff_when_probe_answers(&mut c, &exe.to_string_lossy(), None)
        } else {
            let t = Instant::now();
            (c.request(Control::Handoff { exe: exe.to_string_lossy().into(), cdhash: None }), t.elapsed())
        };
        assert!(matches!(&reply, Control::HandoffRefused { reason: r, .. } if *r == reason), "{reply:?}");
        assert!(took >= limit && took < limit + Duration::from_secs(2), "{reason:?} after {took:?}");
        assert_eq!(ids(c.list()), before);
        assert_typeable(&mut c, a, &format!("after-{reason:?}"));
    }
    // No hung child is left behind.
    let out = std::process::Command::new("/bin/ps").args(["-o", "pid=,command=", "-g", &unsafe { libc::getpgrp() }.to_string()]).output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("sleep 60"), "{}", String::from_utf8_lossy(&out.stdout));
}

/// A refused target never changes anything: not absolute, cdhash pinned to something else, a probe that answers
/// garbage or a schema range this writer cannot meet; a second handoff while one runs is `Busy`; only muyad may ask.
#[test]
fn handoff_refusals_leave_sessions_untouched() {
    let p = InProc::new("rf");
    let mut c = p.client();
    let (a, _) = c.spawn("exec cat", None);
    let before = c.list();
    let garbage = script(&p.dir, "garbage", "echo hello");
    let future = script(&p.dir, "future", "echo 'muya-handoff schemas 7 9'");
    let cases: Vec<(String, Option<String>, HandoffRefusal)> = vec![
        ("muya-ptyd".into(), None, HandoffRefusal::NotSigned),
        (BIN.into(), Some("00".repeat(20)), HandoffRefusal::CdhashMismatch),
        (BIN.into(), Some("zz".into()), HandoffRefusal::CdhashMismatch),
        (garbage.to_string_lossy().into(), None, HandoffRefusal::ProbeFailed),
        (future.to_string_lossy().into(), None, HandoffRefusal::SchemaMismatch),
        ("/nonexistent/muya-ptyd".into(), None, HandoffRefusal::ProbeFailed),
    ];
    for (exe, cdhash, want) in cases {
        match handoff_when_probe_answers(&mut c, &exe, cdhash).0 {
            Control::HandoffRefused { reason, detail } => assert_eq!(reason, want, "{exe}: {detail}"),
            other => panic!("{exe}: {other:?}"),
        }
        assert_eq!(c.list(), before);
    }
    let mut ctl = {
        let (x, y) = UnixStream::pair().unwrap();
        let d = p.d.clone();
        std::thread::spawn(move || d.serve(y));
        Conn::over(x).hello(muya_proto::Role::Muyactl)
    };
    assert!(matches!(ctl.request(Control::Handoff { exe: BIN.into(), cdhash: None }), Control::Error { code: muya_proto::ErrorCode::BadRequest, .. }));
    // Busy: a second request while a (hanging) probe runs.
    let hang = script(&p.dir, "hang", "exec sleep 60");
    let mut c2 = p.client();
    c.send(muya_proto::Frame::Control(Control::Handoff { exe: hang.to_string_lossy().into(), cdhash: None }));
    std::thread::sleep(Duration::from_millis(300));
    assert!(matches!(c2.request(Control::Handoff { exe: BIN.into(), cdhash: None }), Control::HandoffRefused { reason: HandoffRefusal::Busy, .. }));
    assert!(matches!(c.control(), Control::HandoffRefused { reason: HandoffRefusal::ProbeFailed, .. }));
    assert_typeable(&mut c, a, "after-refusals");
}

/// `Spawn.uuid`: carried into `List`, a uuid ptyd holds is refused (never duplicated), a malformed one is refused.
#[test]
fn handoff_spawn_uuid_is_listed_and_idempotent() {
    let p = InProc::new("uu");
    let mut c = p.client();
    let u = uuid(9);
    let (id, _) = c.spawn("exec cat", Some(u.clone()));
    assert_eq!(c.list().iter().find(|s| s.id == id).unwrap().uuid.as_deref(), Some(u.as_str()));
    for bad in [Some(u.clone()), Some("not-a-uuid".to_owned()), Some(u.to_uppercase())] {
        let r = c.request(Control::Spawn { argv: vec!["/bin/cat".into()], cwd: "/tmp".into(), env: vec![], cols: 80, rows: 24, uuid: bad.clone() });
        assert!(matches!(r, Control::Error { code: muya_proto::ErrorCode::BadRequest, .. }), "{bad:?}: {r:?}");
    }
    assert_eq!(c.list().len(), 1);
}

// ---- Resume (P1.4) ----

/// AC8 (d), (e): a wrong writer pid or cdhash exits without accepting; with both right the image serves, and a child
/// already reaped elsewhere (ECHILD) is reported exited with status unknown (-1) instead of hanging.
#[test]
fn handoff_resume_fails_closed_and_maps_reaped_children() {
    let dir = tmpdir("rs");
    let bin = copy_bin(&dir, "muya-ptyd");
    let own = muya_peer::static_cdhash(&bin, muya_peer::PTYD_ID, None).unwrap();
    let mut gone = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let gone_pid = gone.id() as i32;
    gone.wait().unwrap();
    let blob_for = |pid_ok: bool, cdhash: [u8; 20], sock: String| {
        move |pid: i32| Blob {
            schema: 1,
            writer_pid: if pid_ok { pid } else { pid + 1 },
            cdhash: Some(cdhash),
            listener_fd: 4,
            socket_path: sock.clone(),
            next_id: 8,
            build: "test".into(),
            sessions: vec![BlobSession {
                id: 7,
                pid: gone_pid,
                master_fd: 5,
                cols: 80,
                rows: 24,
                exited: None,
                uuid: Some(uuid(7)),
                cwd: "/tmp".into(),
                ring_start: 100,
                ring: b"kept ring".to_vec(),
                tracker: ModeTracker::default(),
            }],
        }
    };
    for (name, pid_ok, cdhash, want) in [("writer pid", false, own, Some(4)), ("cdhash", true, [0xee; 20], Some(5)), ("control", true, own, None)] {
        let sock = dir.join(format!("{}.sock", name.replace(' ', "")));
        let listener = UnixListener::bind(&sock).unwrap();
        let (mut m, mut s) = (0, 0);
        assert_eq!(unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
        let (master, _slave) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
        // Queued before the new image starts: if it ever accepted, this connection would be gone from the backlog.
        let early = UnixStream::connect(&sock).unwrap();
        let (child, _shm) = resume_with(&bin, &listener, master.as_raw_fd(), blob_for(pid_ok, cdhash, sock.to_string_lossy().into()));
        let mut child = KillOnDrop(child);
        match want {
            Some(code) => {
                assert_eq!(wait_exit(&mut child.0, Duration::from_secs(5)), Some(code), "{name}");
                listener.set_nonblocking(true).unwrap();
                assert!(listener.accept().is_ok(), "{name}: the refused image accepted the queued connection");
            }
            None => {
                drop(early);
                let mut c = Conn::connect(&sock).hello(muya_proto::Role::Muyad);
                let deadline = Instant::now() + Duration::from_secs(5);
                let info = loop {
                    let l = c.list();
                    assert_eq!(l.len(), 1);
                    if l[0].exited.is_some() || Instant::now() > deadline {
                        break l[0].clone();
                    }
                    std::thread::sleep(Duration::from_millis(50));
                };
                assert_eq!((info.id, info.pid, info.uuid.as_deref(), info.end_seq), (7, gone_pid, Some(uuid(7).as_str()), 109));
                assert_eq!(info.exited, Some(-1), "a reaped child maps to exited, status unknown");
                assert_eq!(exe_path_of(child.0.id() as i32).as_deref(), Some(bin.as_path()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- End to end through the real binary ----

fn counter_lines(bytes: &[u8]) -> Vec<u64> {
    String::from_utf8_lossy(bytes).split(['\r', '\n']).filter_map(|l| l.strip_prefix("n=")?.parse().ok()).collect()
}

/// AC2 / AC3 at process level: same pid, new image file, every session keeps pid, uuid and ring, the counter's output
/// is contiguous across the handoff, and sessions stay typeable.
#[test]
fn handoff_end_to_end_same_pid_new_image_keeps_sessions() {
    let dir = tmpdir("e2e");
    let old = copy_bin(&dir, "old-muya-ptyd");
    let new = copy_bin(&dir, "new-muya-ptyd");
    let ptyd = PtydProc::start(&dir, &old, &[]);
    let mut c = ptyd.client();
    let (cat, cat_pid) = c.spawn("exec cat", Some(uuid(1)));
    let (counter, _) = c.spawn("i=0; while :; do echo n=$i; i=$((i+1)); sleep 0.005; done", Some(uuid(2)));
    let (marker, _) = c.spawn("printf 'before-%s\\n' handoff; exec cat", None);
    c.attach(marker);
    assert!(c.wait_output(marker, "before-handoff", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(300));
    let before = c.list();
    match handoff_when_probe_answers(&mut c, &new.to_string_lossy(), None).0 {
        Control::HandoffStarting { sessions: 3, schema: 1 } => {}
        other => panic!("{other:?}\n{}", ptyd.log()),
    }
    assert!(c.try_control(Duration::from_secs(10)).is_none() && c.closed, "the exec closes the old connection");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut c = loop {
        if let Ok(s) = UnixStream::connect(&ptyd.sock) {
            let mut c = Conn::over(s);
            c.send(muya_proto::Frame::Control(muya_proto::hello(muya_proto::Role::Muyad, "t")));
            if matches!(c.try_control(Duration::from_secs(2)), Some(Control::Welcome { .. })) {
                break c;
            }
        }
        assert!(Instant::now() < deadline, "the new image did not serve\n{}", ptyd.log());
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(exe_path_of(ptyd.pid()).as_deref(), Some(new.as_path()), "ptyd same pid, new image");
    let after = c.list();
    let key = |l: &[muya_proto::SessionInfo]| l.iter().map(|s| (s.id, s.pid, s.uuid.clone(), s.exited)).collect::<Vec<_>>();
    assert_eq!(key(&after), key(&before));
    for (b, a) in before.iter().zip(&after) {
        assert!(a.end_seq >= b.end_seq, "{b:?} -> {a:?}");
    }
    c.attach(marker);
    assert!(c.wait_output(marker, "before-handoff", Duration::from_secs(5)), "the ring came across");
    c.attach(counter);
    let start = counter_lines(c.output.get(&counter).map_or(&[][..], |v| v)).last().copied().unwrap_or(0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while counter_lines(c.output.get(&counter).map_or(&[][..], |v| v)).last().copied().unwrap_or(0) < start + 20 {
        assert!(Instant::now() < deadline, "the counter stopped");
        c.pump();
    }
    let lines = counter_lines(&c.output[&counter]);
    let first = lines[0];
    assert!(lines.iter().enumerate().all(|(i, n)| *n == first + i as u64), "no output lost or repeated across the handoff");
    assert_typeable(&mut c, cat, "after-handoff");
    assert_eq!(unsafe { libc::kill(cat_pid, 0) }, 0);
    // The new image hands off again (a second update, here back to the first file: the rollback shape of AC64).
    match handoff_when_probe_answers(&mut c, &old.to_string_lossy(), None).0 {
        Control::HandoffStarting { sessions: 3, .. } => {}
        other => panic!("{other:?}\n{}", ptyd.log()),
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while exe_path_of(ptyd.pid()).as_deref() != Some(old.as_path()) {
        assert!(Instant::now() < deadline, "second handoff\n{}", ptyd.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let mut c = ptyd.client();
    assert_eq!(key(&c.list()), key(&before));
    assert_typeable(&mut c, cat, "after-rollback");
}

/// AC6 at process level (D21): a program that exits inside the `MUYA_TEST_HANDOFF_PAUSE_MS` pause is reported with its
/// real status by the new image, because the old image's wait thread only observed it with WNOWAIT.
#[test]
fn handoff_exit_during_pause_is_reaped_by_the_new_image() {
    let dir = tmpdir("pause");
    let old = copy_bin(&dir, "old-muya-ptyd");
    let new = copy_bin(&dir, "new-muya-ptyd");
    let ptyd = PtydProc::start(&dir, &old, &[("MUYA_TEST_HANDOFF_PAUSE_MS", "1500")]);
    let mut c = ptyd.client();
    let (quits, _) = c.spawn("read x; exit 7", None);
    let (stays, _) = c.spawn("exec cat", None);
    // The handing-off connection is busy until the exec: type through a second one, as muyad's held input would.
    let mut typist = ptyd.client();
    std::thread::sleep(Duration::from_millis(200));
    match handoff_when_probe_answers(&mut c, &new.to_string_lossy(), None).0 {
        Control::HandoffStarting { .. } => {}
        other => panic!("{other:?}\n{}", ptyd.log()),
    }
    // Serialized; the old image now pauses. The program exits inside the pause.
    typist.type_in(quits, "go\n");
    let deadline = Instant::now() + Duration::from_secs(10);
    while exe_path_of(ptyd.pid()).as_deref() != Some(new.as_path()) {
        assert!(Instant::now() < deadline, "no handoff\n{}", ptyd.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let mut c = ptyd.client();
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        let l = c.list();
        if let Some(s) = l.iter().find(|s| s.id == quits).and_then(|s| s.exited) {
            break s;
        }
        assert!(Instant::now() < deadline, "exit never reported: {l:?}\n{}", ptyd.log());
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status, 7, "exit during handoff reaped with its real status");
    assert_eq!(c.list().iter().find(|s| s.id == stays).unwrap().exited, None);
    assert_typeable(&mut c, stays, "after-pause");
}

/// `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC` (AC48's switch): the new image exits without serving. The old image is gone
/// (same pid, the process ended), which is what the D19 latch in muyad must observe.
#[test]
fn handoff_crash_after_exec_hook_ends_the_new_image() {
    let dir = tmpdir("crash");
    let old = copy_bin(&dir, "old-muya-ptyd");
    let new = copy_bin(&dir, "new-muya-ptyd");
    let mut ptyd = PtydProc::start(&dir, &old, &[("MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC", "1")]);
    let mut c = ptyd.client();
    c.spawn("exec cat", None);
    assert!(matches!(handoff_when_probe_answers(&mut c, &new.to_string_lossy(), None).0, Control::HandoffStarting { .. }));
    assert_eq!(wait_exit(&mut ptyd.child, Duration::from_secs(10)), Some(70), "{}", ptyd.log());
}

// ---- Image identity (security review M1) ----

// These launch only binaries that already ran: macOS serializes every first launch of a new file (~0.3 s), and a
// queue of them stalls the other tests' probes past their 2 s timeout.

/// M1: the probe and verify children run only when the image the kernel loaded has the pinned cdhash; a child's own
/// report proves nothing. An impostor at the target path is killed before its first instruction.
#[test]
fn handoff_impostor_child_is_killed_before_it_runs() {
    let dir = tmpdir("imp");
    let old = std::fs::canonicalize(BIN).unwrap();
    let pin = muya_proto::hex(&muya_peer::static_cdhash(&old, muya_peer::PTYD_ID, None).unwrap());
    let marker = dir.join("impostor-ran");
    let fake = impostor(&dir, "fake-muya-ptyd", &marker, &pin);
    let ptyd = PtydProc::start(&dir, &old, &[]);
    let mut c = ptyd.client();
    let (a, _) = c.spawn("exec cat", None);
    let before = c.list();
    match c.request(Control::Handoff { exe: fake.to_string_lossy().into(), cdhash: Some(pin.clone()) }) {
        Control::HandoffRefused { reason: HandoffRefusal::CdhashMismatch, detail } => assert!(detail.contains("kernel loaded"), "{detail}"),
        other => panic!("{other:?}\n{}", ptyd.log()),
    }
    assert!(!marker.exists(), "the impostor ran");
    // Not proc_pidpath: the swap test hard-links this same file, so its reported name is ambiguous.
    assert_eq!(unsafe { libc::kill(ptyd.pid(), 0) }, 0);
    assert_eq!(c.list(), before);
    assert_typeable(&mut c, a, "after-impostor");
}

/// M1: the exec addresses the target by path, so it first checks the path still names the file that was validated.
/// Here the file is replaced inside the pause between `HandoffStarting` and the exec.
#[test]
fn handoff_target_replaced_before_exec_is_not_execd() {
    let dir = tmpdir("swap");
    let old = std::fs::canonicalize(BIN).unwrap();
    let new = dir.join("new-muya-ptyd");
    std::fs::hard_link(&old, &new).unwrap();
    let marker = dir.join("impostor-ran");
    let fake = impostor(&dir, "fake", &marker, "none");
    let ptyd = PtydProc::start(&dir, &old, &[("MUYA_TEST_HANDOFF_PAUSE_MS", "1500")]);
    let mut c = ptyd.client();
    let (a, _) = c.spawn("exec cat", Some(uuid(4)));
    let before = c.list();
    match handoff_when_probe_answers(&mut c, &new.to_string_lossy(), None).0 {
        Control::HandoffStarting { sessions: 1, .. } => {}
        other => panic!("{other:?}\n{}", ptyd.log()),
    }
    std::fs::rename(&fake, &new).unwrap();
    match c.try_control(Duration::from_secs(10)) {
        Some(Control::HandoffRefused { reason: HandoffRefusal::ExecFailed, detail }) => assert!(detail.contains("replaced"), "{detail}"),
        other => panic!("{other:?}\n{}", ptyd.log()),
    }
    assert!(!marker.exists(), "the replaced target was exec'd");
    assert_eq!(unsafe { libc::kill(ptyd.pid(), 0) }, 0);
    assert_eq!(c.list(), before);
    assert_typeable(&mut c, a, "after-swap");
}
