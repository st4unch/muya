//! Security review M2 (PRD update-keeps-sessions D11): a release-profile build without test hooks treats an unreadable
//! Team ID as a refusal. Its own test binary, so the nested release build does not run beside the timed handoff tests.

mod common;

use common::*;
use muya_proto::{Control, HandoffRefusal};
use muya_ptyd::handoff::{Blob, BlobSession};
use muya_ptyd::tracker::ModeTracker;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::Duration;

/// A `cargo build --release -p muya-ptyd` binary: no `test-hooks`, and unsigned, so its Team ID reads as None.
fn plain_release_ptyd() -> std::path::PathBuf {
    static BUILT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("plain-release");
            let st = std::process::Command::new(env!("CARGO"))
                .args(["build", "--release", "--locked", "-p", "muya-ptyd", "--target-dir"])
                .arg(&target)
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(st.success(), "release build of muya-ptyd failed");
            std::fs::canonicalize(target.join("release/muya-ptyd")).unwrap()
        })
        .clone()
}

/// M2 (D11): in a build without test hooks, no readable Team ID refuses the handoff before any probe runs, even for a
/// validly signed and pinned target, and refuses the resume whether or not the blob pins a cdhash.
#[test]
fn handoff_release_build_without_team_refuses_handoff_and_resume() {
    let dir = tmpdir("rel");
    let bin = plain_release_ptyd();
    let image = std::fs::read(&bin).unwrap();
    assert!(!image.windows(10).any(|w| w == b"MUYA_TEST_"), "the plain build carries test hooks or the unsigned branch");
    let own = muya_peer::static_cdhash(&bin, muya_peer::PTYD_ID, None).unwrap();
    let twin = dir.join("twin-muya-ptyd");
    std::fs::copy(&bin, &twin).unwrap();
    let marker = dir.join("impostor-ran");
    let fake = impostor(&dir, "fake", &marker, "none");
    {
        // PtydProc removes its directory when dropped.
        let ptyd = PtydProc::start(&tmpdir("relp"), &bin, &[]);
        let mut c = ptyd.client();
        let (a, _) = c.spawn("exec cat", None);
        let before = c.list();
        for (exe, pin) in [(&twin, Some(muya_proto::hex(&own))), (&fake, None)] {
            match c.request(Control::Handoff { exe: exe.to_string_lossy().into(), cdhash: pin }) {
                Control::HandoffRefused { reason: HandoffRefusal::NotSigned, detail } => assert!(detail.contains("Team ID"), "{detail}"),
                other => panic!("{}: {other:?}\n{}", exe.display(), ptyd.log()),
            }
        }
        assert!(!marker.exists(), "a probe ran");
        assert_eq!(exe_path_of(ptyd.pid()).as_deref(), Some(bin.as_path()));
        assert_eq!(c.list(), before);
        assert_typeable(&mut c, a, "after-release-refusal");
    }
    for (name, cdhash) in [("unpinned", None), ("pinned", Some(own))] {
        let sock = dir.join(format!("{name}.sock"));
        let listener = UnixListener::bind(&sock).unwrap();
        let (mut m, mut s) = (0, 0);
        assert_eq!(unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
        let (master, _slave) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
        let path = sock.to_string_lossy().into_owned();
        let make = |pid: i32| Blob {
            schema: 1,
            writer_pid: pid,
            cdhash,
            listener_fd: 4,
            socket_path: path.clone(),
            next_id: 2,
            build: "test".into(),
            sessions: vec![BlobSession { id: 1, pid: 1, master_fd: 5, cols: 80, rows: 24, exited: Some(0), uuid: None, cwd: String::new(), ring_start: 0, ring: vec![], tracker: ModeTracker::default() }],
        };
        let (child, _shm) = resume_with(&bin, &listener, master.as_raw_fd(), make);
        let mut child = KillOnDrop(child);
        assert_eq!(wait_exit(&mut child.0, Duration::from_secs(5)), Some(5), "{name} blob resumed by a release image without a Team ID");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
