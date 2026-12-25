//! What the model proxy keeps in memory (docs/prd-agent-model-providers.md AC-10, §7.3 "Sizes"). The proxy runs inside this
//! test process, so this process is measured: a file of its own, one test at a time.

#[path = "common/model_rig.rs"]
mod rig;

use rig::*;
use serde_json::json;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

static ALONE: Mutex<()> = Mutex::new(());

fn resident() -> u64 {
    // SAFETY: plain data, and the buffer has the size that is passed.
    let mut i: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let n = unsafe { libc::proc_pidinfo(std::process::id() as i32, libc::PROC_PIDTASKINFO, 0, (&mut i as *mut libc::proc_taskinfo).cast(), size) };
    assert_eq!(n, size);
    i.pti_resident_size
}

/// How far the resident memory rose above what it was at the start, while `work` ran.
fn growth(work: impl FnOnce()) -> u64 {
    let (before, done) = (resident(), Arc::new(AtomicBool::new(false)));
    let peak = Arc::new(AtomicU64::new(before));
    let watch = std::thread::spawn({
        let (done, peak) = (done.clone(), peak.clone());
        move || {
            while !done.load(Ordering::Relaxed) {
                peak.fetch_max(resident(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    });
    work();
    peak.fetch_max(resident(), Ordering::Relaxed);
    done.store(true, Ordering::Relaxed);
    watch.join().unwrap();
    peak.load(Ordering::Relaxed) - before
}

#[test]
fn ac10_a_caller_that_stops_reading_a_50_mib_stream_holds_the_provider_back() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let step = json!([{"path": "/v1/chat/completions", "events": ["x".repeat(4096)], "repeat": 12800, "then": "hang"}]);
    let provider = Provider::start(dir.path(), "model", Some(step));
    let grant = proxy.grant(PROVIDER, FORMATS[0], provider.port);
    let mut pi = stand_in(&dir, &proxy, FORMATS[0]).bound(&grant);
    let total = || provider.of("bytes").last().map_or(0, |l| l["total"].as_u64().unwrap());
    let grown = growth(|| {
        pi.pi.say("READ 4096");
        assert_eq!(text(&pi.pi.turn(SOON).unwrap().1), "paused");
        std::thread::sleep(Duration::from_secs(10));
    });
    println!("AC-10: {} bytes left the provider, resident memory of the proxy's process grew by {grown} bytes", total());
    assert!(total() > 0 && total() < 8 << 20, "{}", total());
    assert!(grown < 16 << 20, "{grown}");
    assert!(provider.of("close").is_empty());
}

/// Writes a request whose body is `length` bytes from one small buffer, and returns the status.
fn huge(socket: &std::path::Path, head: &str, pieces: usize, chunked: bool) -> Option<u16> {
    let mut to = std::os::unix::net::UnixStream::connect(socket).unwrap();
    to.set_read_timeout(Some(SOON)).unwrap();
    to.set_write_timeout(Some(SOON)).unwrap();
    to.write_all(head.as_bytes()).unwrap();
    let piece = vec![b' '; 64 << 10];
    for _ in 0..pieces {
        let sent = if chunked { to.write_all(b"10000\r\n").and_then(|()| to.write_all(&piece)).and_then(|()| to.write_all(b"\r\n")) } else { to.write_all(&piece) };
        if sent.is_err() {
            break;
        }
    }
    if chunked {
        let _ = to.write_all(b"0\r\n\r\n");
    }
    let mut answer = Vec::new();
    let _ = to.read_to_end(&mut answer);
    parse(&answer).map(|g| g.status)
}

#[test]
fn ac12_a_body_over_the_limit_is_refused_before_it_is_kept_and_a_stranger_uses_none() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = short_dir();
    let proxy = Proxy::new(dir.path());
    let grant = proxy.grant(PROVIDER, FORMATS[0], 9);
    let socket = proxy.proxy.socket().to_path_buf();
    let path = format!("POST /m/{PROVIDER}/chat/completions HTTP/1.1\r\nhost: a\r\nconnection: close\r\n");

    // Not bound to this process yet: it is a stranger.
    let declared = format!("{path}content-length: {}\r\n\r\n", 512 * (64 << 10));
    assert_eq!(huge(&socket, &declared, 512, false), None);
    assert_eq!(proxy.proxy.bodies_peak(), 0);

    grant.bind(std::process::id() as i32).unwrap();
    let declared = format!("{path}content-length: {}\r\n\r\n", 513 * (64 << 10));
    let grown = growth(|| assert_eq!(huge(&socket, &declared, 513, false), Some(413)));
    println!("a declared body of 32 MiB and 64 KiB: memory grew by {grown} bytes");
    assert_eq!(proxy.proxy.bodies_peak(), 0);
    assert!(grown < 16 << 20, "{grown}");

    let chunked = format!("{path}transfer-encoding: chunked\r\n\r\n");
    let grown = growth(|| assert_eq!(huge(&socket, &chunked, 1200, true), Some(413)));
    println!("a body of 75 MiB without a length: memory grew by {grown} bytes, {} were counted", proxy.proxy.bodies_peak());
    assert!(proxy.proxy.bodies_peak() > 0 && proxy.proxy.bodies_peak() <= 32 << 20);
    assert!(grown < 72 << 20, "{grown}");
}
