//! O4: the real `muyad` binary meeting an unverified ptyd peer at start must stay up, send it nothing, report it and
//! retry with a capped backoff; an unsigned build verifies any same-user peer, so `MUYA_TEST_PTYD_REFUSE_WHILE` refuses.

use muya_proto::{Control, Decoder, Frame, Role};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Run {
    dir: PathBuf,
    child: Child,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A stand-in ptyd: counts connections, records every byte, answers hello so a verified link can form.
fn fake_ptyd(sock: &Path) -> (Arc<Mutex<Vec<u8>>>, Arc<AtomicUsize>) {
    let listener = UnixListener::bind(sock).unwrap();
    let (got, accepts) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicUsize::new(0)));
    let (seen, n) = (got.clone(), accepts.clone());
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            n.fetch_add(1, Ordering::SeqCst);
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut w = s.try_clone().unwrap();
                let mut r = s;
                let (mut dec, mut buf) = (Decoder::default(), [0u8; 4096]);
                while let Ok(k) = r.read(&mut buf) {
                    if k == 0 {
                        return;
                    }
                    seen.lock().unwrap().extend_from_slice(&buf[..k]);
                    dec.push(&buf[..k]);
                    while let Ok(Some(Frame::Control(c))) = dec.next_frame() {
                        let reply = match c {
                            Control::Hello { .. } => Control::Welcome { major: muya_proto::PROTO_MAJOR, minor: muya_proto::PROTO_MINOR, server_build: "fake".into() },
                            Control::List => Control::Sessions { sessions: vec![] },
                            _ => Control::Ok,
                        };
                        let _ = w.write_all(&Frame::Control(reply).encode());
                    }
                }
            });
        }
    });
    (got, accepts)
}

fn upgrade_status(sock: &Path) -> serde_json::Value {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "o4-test")).encode()).unwrap();
    s.write_all(&Frame::Control(Control::Rpc { req: 1, method: "upgrade.status".into(), params: "{}".into() }).encode()).unwrap();
    let (mut dec, mut buf, end, mut other) = (Decoder::default(), [0u8; 65536], Instant::now() + Duration::from_secs(20), Vec::new());
    while Instant::now() < end {
        match s.read(&mut buf) {
            Ok(0) => panic!("muyad closed the connection; frames: {other:?}"),
            Ok(n) => dec.push(&buf[..n]),
            Err(_) => {}
        }
        while let Ok(Some(f)) = dec.next_frame() {
            match f {
                Frame::Control(Control::RpcReply { req: 1, ok, result }) => {
                    assert!(ok, "upgrade.status failed: {result}");
                    return serde_json::from_str(&result).unwrap();
                }
                Frame::Control(c) => other.push(format!("{c:?}")),
                _ => {}
            }
        }
    }
    panic!("no upgrade.status reply; frames: {other:?}");
}

#[test]
fn muyad_start_with_unverified_ptyd_stays_up_refuses_and_relinks() {
    let dir = PathBuf::from(format!("/tmp/mus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["home", "state"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let (msock, psock, gate) = (dir.join("m.sock"), dir.join("p.sock"), dir.join("refuse"));
    std::fs::write(&gate, b"").unwrap();
    let (got, accepts) = fake_ptyd(&psock);
    // A stand-in opencode where the daemon looks before the host's install paths: a real one can take 20 s to
    // fail under a throwaway HOME, longer than these tests wait for an answer.
    let opencode_stub = dir.join("home/.opencode/bin/opencode");
    std::fs::create_dir_all(opencode_stub.parent().unwrap()).unwrap();
    std::fs::write(&opencode_stub, "#!/bin/sh\necho '[]'\n").unwrap();
    std::fs::set_permissions(&opencode_stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .args(["--socket".as_ref(), msock.as_os_str(), "--ptyd".as_ref(), psock.as_os_str(), "--state-dir".as_ref(), dir.join("state").as_os_str()])
        .env("HOME", dir.join("home"))
        // First on PATH too: this daemon inherits the host PATH, where a bare `opencode` would be tried first.
        .env("PATH", format!("{}:{}", opencode_stub.parent().unwrap().display(), std::env::var("PATH").unwrap_or_default()))
        .env("MUYA_TEST_PTYD_REFUSE_WHILE", &gate)
        // The stand-in is not a ptyd image: once linked, D15 would send it a Handoff it never answers (20 s link hold).
        .env("MUYA_TEST_DISABLE_HANDOFF", "1")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut run = Run { dir: dir.clone(), child };
    let start = Instant::now();
    while !msock.exists() {
        assert!(run.child.try_wait().unwrap().is_none(), "muyad exited at start instead of serving: {:?}", run.child.try_wait());
        assert!(start.elapsed() < Duration::from_secs(15), "muyad never bound its socket");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(5));
    assert!(run.child.try_wait().unwrap().is_none(), "muyad exited while the impostor held the socket");
    let st = upgrade_status(&msock);
    assert_eq!((st["ptyd_unverified"].clone(), st["ptyd_linked"].clone()), (true.into(), false.into()), "{st}");
    let refused_accepts = accepts.load(Ordering::SeqCst);
    assert!(refused_accepts >= 2, "the link was retried, got {refused_accepts} connects");
    assert!(refused_accepts <= 8, "retries are backed off, got {refused_accepts} connects in ~6 s");
    assert!(got.lock().unwrap().is_empty(), "the unverified peer received {} bytes", got.lock().unwrap().len());
    // Once the socket holds a peer that verifies, the background retry links without any request asking for ptyd.
    std::fs::remove_file(&gate).unwrap();
    let t = Instant::now();
    while got.lock().unwrap().is_empty() {
        assert!(t.elapsed() < Duration::from_secs(40), "muyad never re-linked after the impostor left");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(run.child.try_wait().unwrap().is_none());
    let st = upgrade_status(&msock);
    assert_eq!((st["ptyd_unverified"].clone(), st["ptyd_linked"].clone()), (false.into(), true.into()), "{st}");
}
