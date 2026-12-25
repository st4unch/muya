//! Notes vault sync, end to end (P2 task 10): real `muyad` processes, each in its own temp HOME with its
//! own vault, paired over the bridge on loopback and driven only through the RPC socket as the operator.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------------------------

/// Pairing binds fixed loopback ports: one pairing at a time across the tests of this file.
static PORTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SEQ: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static DIRS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What a failed wait prints: every daemon of this test, as the operator would see it (no addresses).
fn diagnose() -> String {
    let dirs = DIRS.with(|d| d.borrow().clone());
    let mut out = String::new();
    for dir in dirs {
        let mut app = App::connect(&dir.join("m.sock"));
        let mut st = app.rpc("notes_sync.status", json!({})).unwrap_or(Value::Null);
        st["local_addrs"] = Value::Null;
        st["vault_path"] = Value::Null;
        out += &format!("\n{}: {st}", dir.file_name().unwrap().to_string_lossy());
        if std::env::var_os("VS_TREE").is_some() {
            let o = Command::new("/usr/bin/find").arg(dir.join("home/.claude/muya-vault-sync")).output().unwrap();
            out += &String::from_utf8_lossy(&o.stdout);
            for f in std::fs::read_dir(dir.join("home/.claude/muya-vault-sync")).unwrap().flatten() {
                if f.file_name().to_string_lossy().starts_with("base-") || f.file_name().to_string_lossy() == "manifest.json" {
                    out += &format!("\n{:?}: {}", f.file_name(), std::fs::read_to_string(f.path()).unwrap_or_default());
                }
            }
        }
    }
    out
}

fn until(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !ok() {
        assert!(Instant::now() < end, "timed out after {secs}s: {what}{}", diagnose());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Holds for `secs` and fails the moment `bad()` is true: the negative form of `until`.
fn never(what: &str, secs: u64, mut bad: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        assert!(!bad(), "happened within {secs}s: {what}{}", diagnose());
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct App {
    s: UnixStream,
    dec: Decoder,
    next: u64,
    events: Vec<(String, Value)>,
}

impl App {
    fn connect(sock: &Path) -> Self {
        let end = Instant::now() + Duration::from_secs(20);
        let s = loop {
            match UnixStream::connect(sock) {
                Ok(s) => break s,
                Err(e) if Instant::now() < end => {
                    let _ = e;
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => panic!("{}: {e}", sock.display()),
            }
        };
        s.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let mut a = Self { s, dec: Decoder::default(), next: 1, events: vec![] };
        a.s.write_all(&Frame::Control(muya_proto::hello(Role::App, "vault-sync-e2e")).encode()).unwrap();
        assert!(matches!(a.read_control(Duration::from_secs(20)), Some(Control::Welcome { .. })));
        a
    }

    /// Reads until `limit`; events are recorded on the way. `None` = nothing but events arrived.
    fn read_control(&mut self, limit: Duration) -> Option<Control> {
        let end = Instant::now() + limit;
        loop {
            while let Some(f) = self.dec.next_frame().unwrap() {
                if let Frame::Control(c) = f {
                    if let Control::Event { name, payload } = c {
                        self.events.push((name, serde_json::from_str(&payload).unwrap_or(Value::Null)));
                        continue;
                    }
                    return Some(c);
                }
            }
            if Instant::now() >= end {
                return None;
            }
            let mut buf = [0u8; 65536];
            match self.s.read(&mut buf) {
                Ok(0) => panic!("muyad closed the socket"),
                Ok(n) => self.dec.push(&buf[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => panic!("socket: {e}"),
            }
        }
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let req = self.next;
        self.next += 1;
        let c = Control::Rpc { req, method: method.into(), params: params.to_string() };
        self.s.write_all(&Frame::Control(c).encode()).unwrap();
        loop {
            match self.read_control(Duration::from_secs(90)) {
                Some(Control::RpcReply { req: r, ok, result }) if r == req => {
                    return if ok { Ok(serde_json::from_str(&result).unwrap()) } else { Err(result) };
                }
                Some(_) => {}
                None => panic!("no reply to {method}"),
            }
        }
    }

    fn event(&mut self, name: &str) -> Value {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some((_, p)) = self.events.iter().find(|(n, _)| n == name) {
                return p.clone();
            }
            assert!(Instant::now() < end, "no event {name}; saw {:?}", self.events);
            let _ = self.read_control(Duration::from_millis(200));
        }
    }
}

struct Node {
    label: String,
    dir: PathBuf,
    home: PathBuf,
    vault: PathBuf,
    spki: String,
    child: Reaper,
    app: App,
    joined: Option<Instant>,
}

impl Drop for Node {
    fn drop(&mut self) {
        // The daemon must be gone first, or it recreates files in the directory being removed.
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Kills and reaps the one child it wraps when dropped, so a panic while the daemon starts leaks nothing.
struct Reaper(Child);

impl std::ops::Deref for Reaper {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for Reaper {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_reaper_kills_its_child_when_dropped() {
    let child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let pid = child.id().to_string();
    drop(Reaper(child));
    let alive = Command::new("/bin/kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success();
    assert!(!alive, "the wrapped child must be dead after the drop");
}

fn spawn_muyad(dir: &Path, home: &Path) -> Reaper {
    let _ = std::fs::remove_file(dir.join("m.sock"));
    let _ = std::fs::remove_file(dir.join("bridge.sock"));
    let child = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("MUYA_BRIDGE_SOCK", dir.join("bridge.sock"))
        .arg("--socket")
        .arg(dir.join("m.sock"))
        .arg("--ptyd")
        .arg(dir.join("p.sock"))
        .stderr(if std::env::var_os("VS_DEBUG").is_some() { std::process::Stdio::inherit() } else { std::process::Stdio::null() })
        .spawn()
        .unwrap();
    Reaper(child)
}

fn wait_socket(dir: &Path) {
    let m = dir.join("m.sock");
    until("muyad socket", 30, || m.exists() && UnixStream::connect(&m).is_ok());
}

impl Node {
    fn start(tag: &str) -> Node {
        let dir = PathBuf::from(format!("/tmp/muya-vs-{tag}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let vault = dir.join("vault");
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        std::fs::write(vault.join(".obsidian/app.json"), format!("{{\"own\":\"{tag}\"}}")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let (dir, home, vault) = (dir.canonicalize().unwrap(), home.canonicalize().unwrap(), vault.canonicalize().unwrap());
        std::fs::write(home.join(".claude/muya-vault-config.json"), json!({ "vault_path": vault }).to_string()).unwrap();
        // A stand-in opencode: a real one can take 20 s to fail under a throwaway HOME.
        let stub = home.join(".opencode/bin/opencode");
        std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
        std::fs::write(&stub, "#!/bin/sh\necho '[]'\n").unwrap();
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let child = spawn_muyad(&dir, &home);
        wait_socket(&dir);
        let app = App::connect(&dir.join("m.sock"));
        eprintln!("[vault-sync e2e] {tag}: muyad pid {}", child.id());
        DIRS.with(|d| d.borrow_mut().push(dir.clone()));
        Node { label: tag.to_string(), dir, home, vault, spki: String::new(), child, app, joined: None }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Kills only the child this node started, then starts a new one on the same HOME.
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.child = spawn_muyad(&self.dir, &self.home);
        wait_socket(&self.dir);
        self.app = App::connect(&self.dir.join("m.sock"));
        eprintln!("[vault-sync e2e] {}: restarted, muyad pid {}", self.label, self.child.id());
    }

    fn status(&mut self) -> Value {
        self.app.rpc("notes_sync.status", json!({})).unwrap()
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.app.rpc(method, params)
    }

    fn put(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let p = self.vault.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn get(&self, rel: &str) -> Option<Vec<u8>> {
        std::fs::read(self.vault.join(rel)).ok()
    }

    fn text(&self, rel: &str) -> Option<String> {
        self.get(rel).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn has(&self, rel: &str, bytes: impl AsRef<[u8]>) -> bool {
        self.get(rel).as_deref() == Some(bytes.as_ref())
    }

    fn rm(&self, rel: &str) {
        std::fs::remove_file(self.vault.join(rel)).unwrap();
    }

    /// Every synced-looking file (no dot-directories), relative path -> bytes.
    fn notes(&self) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        walk(&self.vault, &self.vault, &mut out, true);
        out
    }

    /// The whole vault, dot-files included.
    fn everything(&self) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        walk(&self.vault, &self.vault, &mut out, false);
        out
    }

    fn conflict_copies(&self) -> Vec<String> {
        self.notes().keys().filter(|k| k.contains(" (conflict ")).cloned().collect()
    }

    /// Is `bytes` kept in this node's version history under `rel`?
    fn versions_hold(&self, rel: &str, bytes: &[u8]) -> bool {
        let dir = self.home.join(".claude/muya-vault-sync/versions");
        let Ok(rd) = std::fs::read_dir(dir) else { return false };
        rd.flatten().any(|snap| std::fs::read(snap.path().join(rel)).map(|b| b == bytes).unwrap_or(false))
    }

    fn device(&mut self, other: &Node) -> Value {
        let st = self.status();
        st["devices"].as_array().unwrap().iter().find(|d| d["spki_hash"] == json!(other.spki)).cloned().unwrap_or(Value::Null)
    }

    fn stats(&mut self) -> Value {
        self.status()["stats"].clone()
    }

    fn set_config(&mut self, v: Value) {
        self.rpc("notes_sync.set_config", v).unwrap();
    }

    fn set_device(&mut self, other_spki: &str, on: bool, addrs: &[String]) {
        self.rpc("notes_sync.set_device", json!({ "spki_hash": other_spki, "sync": on, "addrs": addrs })).unwrap();
    }

    /// Loopback address of this daemon's sync endpoint (status lists the other interfaces only).
    fn loopback(&mut self) -> String {
        let st = self.status();
        let first = st["local_addrs"][0].as_str().unwrap_or_else(|| panic!("no local address in {st}")).to_string();
        format!("127.0.0.1:{}", first.rsplit(':').next().unwrap())
    }

    /// True when this daemon reported LAN discovery off (its mDNS setup failed and it fell back to typed addresses).
    fn lan_discovery_off(&self) -> bool {
        let dir = self.home.join(".claude/muya-audit");
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains("notes_sync.lan_discovery")))
    }

    fn udp_sockets(&self) -> Vec<String> {
        let out = Command::new("/usr/sbin/lsof").args(["-nP", "-a", "-p", &self.pid().to_string(), "-i", "UDP"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().skip(1).map(str::to_string).collect()
    }
}

/// An IPv4 interface that is up, running, multicast-capable and has a LAN-private address (discovery drops every
/// other address); mDNS tests skip without one.
fn multicast_interface() -> bool {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that is read here and freed once.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return false;
        }
        let (mut found, mut cur) = (false, list);
        while !cur.is_null() {
            let i = &*cur;
            let want = (libc::IFF_UP | libc::IFF_RUNNING | libc::IFF_MULTICAST) as u32;
            if !i.ifa_addr.is_null() && i.ifa_addr.read().sa_family as i32 == libc::AF_INET && i.ifa_flags & want == want {
                let ip = std::net::Ipv4Addr::from(u32::from_be((*(i.ifa_addr as *const libc::sockaddr_in)).sin_addr.s_addr));
                found |= ip.is_private() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64);
            }
            cur = i.ifa_next;
        }
        libc::freeifaddrs(list);
        found
    }
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>, skip_dot: bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if skip_dot && name.starts_with('.') {
            continue;
        }
        let ft = e.file_type().unwrap();
        if ft.is_dir() {
            walk(root, &e.path(), out, skip_dot);
        } else if ft.is_file() {
            out.insert(e.path().strip_prefix(root).unwrap().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap());
        }
    }
}

fn free_pair() -> (u16, u16) {
    loop {
        let a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = a.local_addr().unwrap().port();
        if p < 65000 && std::net::TcpListener::bind(("127.0.0.1", p + 1)).is_ok() {
            return (p, p + 1);
        }
    }
}

/// Bridge pairing over loopback (SPAKE2 + code check), both sides confirmed. Records both spki hashes.
fn pair(listener: &mut Node, dialer: &mut Node) {
    let _ports = PORTS.lock().unwrap_or_else(|e| e.into_inner());
    let (data_port, pairing_port) = free_pair();
    let (data, pairing) = (format!("127.0.0.1:{data_port}"), format!("127.0.0.1:{pairing_port}"));
    listener.app.events.retain(|(n, _)| n != "bridge://sas-compare");
    listener.rpc("bridge.remote_listen", json!({ "enable": true, "iface": data })).unwrap();
    let invite = listener.rpc("bridge.pair_invite", json!({})).unwrap();
    listener.rpc("bridge.pair_start_listener", json!({ "pairingIface": pairing })).unwrap();
    let pin = invite["pin"].as_str().unwrap().to_string();
    listener.spki = invite["our_spki"].as_str().unwrap().to_string();
    let dialed = dialer.rpc("bridge.pair_connect", json!({ "addr": pairing, "pin": pin, "label": dialer.label })).unwrap();
    let sas = dialed["sas"].as_str().unwrap().to_string();
    let compare = listener.app.event("bridge://sas-compare");
    assert_eq!(compare["sas"].as_str().unwrap(), sas, "both sides show the same code");
    dialer.spki = compare["peerSpki"].as_str().unwrap().to_string();
    listener
        .rpc("bridge.pair_confirm_sas", json!({ "peerSpki": dialer.spki, "sasOk": true, "label": dialer.label, "theirSas": sas }))
        .unwrap();
    dialer.rpc("bridge.pair_confirm_sas", json!({ "peerSpki": listener.spki, "sasOk": true, "label": listener.label })).unwrap();
}

/// Enables sync on `n` (own label, local network only) without any device yet.
fn enable(n: &mut Node, mode: Value) {
    let label = n.label.clone();
    n.set_config(json!({ "enabled": true, "network": "Local", "mode": mode, "device_label": label }));
    until("sync idle", 20, || n.status()["state"] == json!("Idle"));
}

/// Like `enable`, with LAN discovery switched on in the same call (one endpoint start).
fn enable_lan(n: &mut Node, mode: Value) {
    let label = n.label.clone();
    n.set_config(json!({ "enabled": true, "network": "Local", "lan_discovery": true, "mode": mode, "device_label": label }));
    until("sync idle", 20, || n.status()["state"] == json!("Idle"));
}

/// Both sides add the other to the group with its loopback address, then wait until each sees the other connected.
fn join(a: &mut Node, b: &mut Node) {
    let (addr_a, addr_b) = (a.loopback(), b.loopback());
    let (sa, sb) = (a.spki.clone(), b.spki.clone());
    a.set_device(&sb, true, &[addr_b]);
    b.set_device(&sa, true, &[addr_a]);
    (a.joined, b.joined) = (Some(Instant::now()), Some(Instant::now()));
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        let (da, db) = (a.device(b), b.device(a));
        if da["connection"] == json!("Direct") && db["connection"] == json!("Direct") {
            break;
        }
        assert!(Instant::now() < end, "timed out: a and b connected\n a sees {da}\n b sees {db}\n a: {}\n b: {}", a.status(), b.status());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Two paired daemons with sync on in `Realtime` and joined, vaults empty.
fn duo() -> (Node, Node) {
    let (mut a, mut b) = (Node::start("mac-a"), Node::start("mac-b"));
    pair(&mut a, &mut b);
    enable(&mut a, json!("Realtime"));
    enable(&mut b, json!("Realtime"));
    join(&mut a, &mut b);
    (a, b)
}

/// Two paired daemons with sync on in `Manual` and joined, vaults empty.
fn manual_duo() -> (Node, Node) {
    let (mut a, mut b) = (Node::start("mac-a"), Node::start("mac-b"));
    pair(&mut a, &mut b);
    enable(&mut a, json!("Manual"));
    enable(&mut b, json!("Manual"));
    // A Manual device never dials on its own, so there is no connection to wait for.
    let (addr_a, addr_b, sa, sb) = (a.loopback(), b.loopback(), a.spki.clone(), b.spki.clone());
    a.set_device(&sb, true, &[addr_b]);
    b.set_device(&sa, true, &[addr_a]);
    (a, b)
}

/// Waits until `n`'s round counter has stopped moving for a few seconds.
fn stay_settled_rounds(n: &mut Node) {
    let mut last = n.stats()["rounds"].clone();
    let mut since = Instant::now();
    until("rounds settle", 30, || {
        let now = n.stats()["rounds"].clone();
        if now != last {
            last = now;
            since = Instant::now();
        }
        since.elapsed() > Duration::from_secs(3)
    });
}

/// Waits until both sides are idle and their rounds and notices stopped growing.
fn quiet(a: &mut Node, b: &mut Node) {
    let mut last = (Value::Null, Value::Null);
    let mut since = Instant::now();
    until("counters settle", 60, || {
        let now = (a.stats(), b.stats());
        if now != last {
            last = now;
            since = Instant::now();
        }
        since.elapsed() > Duration::from_secs(4) && a.status()["state"] == json!("Idle") && b.status()["state"] == json!("Idle")
    });
}

/// Fails if any node's counters (rounds, notices) move during `secs`: the settled state must stay settled.
fn stay_settled(what: &str, nodes: &mut [&mut Node], secs: u64) {
    let start: Vec<Value> = nodes.iter_mut().map(|n| n.stats()).collect();
    never(&format!("a round or notice after {what} had settled (counters were {start:?})"), secs, || nodes.iter_mut().zip(&start).any(|(n, s)| n.stats() != *s));
}

/// Like `quiet`, for any number of nodes, with a longer still window: a round that writes a file is followed by
/// one more round once the watcher's debounce has seen that write (observed 2 s later), then nothing.
fn quiet_all(nodes: &mut [&mut Node]) {
    let mut last: Vec<Value> = Vec::new();
    let mut since = Instant::now();
    until("counters settle", 60, || {
        let now: Vec<Value> = nodes.iter_mut().map(|n| n.stats()).collect();
        if now != last {
            last = now;
            since = Instant::now();
        }
        since.elapsed() > Duration::from_secs(8) && nodes.iter_mut().all(|n| n.status()["state"] == json!("Idle"))
    });
}

fn blob(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

// ---------------------------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------------------------

/// AC1: with sync off the daemon owns no UDP socket and the vault is not touched; on, it has one; off again, none.
#[test]
fn off_means_no_endpoint_and_no_writes() {
    let mut a = Node::start("mac-a");
    a.put("n.md", "note");
    let before = a.everything();
    let mtimes = |n: &Node| -> Vec<std::time::SystemTime> {
        let mut v: Vec<_> = n.everything().keys().map(|k| std::fs::metadata(n.vault.join(k)).unwrap().modified().unwrap()).collect();
        v.sort();
        v
    };
    let m0 = mtimes(&a);
    assert_eq!(a.status()["state"], json!("Off"));
    std::thread::sleep(Duration::from_secs(2));
    assert!(a.udp_sockets().is_empty(), "sync off, UDP: {:?}", a.udp_sockets());
    assert_eq!((a.everything(), mtimes(&a)), (before.clone(), m0.clone()), "vault untouched while off");

    enable(&mut a, json!("Realtime"));
    until("endpoint open", 30, || !a.udp_sockets().is_empty());
    a.set_config(json!({ "enabled": false }));
    until("endpoint closed", 30, || a.udp_sockets().is_empty());
    assert_eq!(a.status()["state"], json!("Off"));
    assert_eq!((a.everything(), mtimes(&a)), (before, m0), "vault untouched after on and off again");
}

/// AC2: a new note on A reaches B; an edit on B comes back; then nothing keeps going back and forth.
#[test]
fn create_and_edit_flow_both_ways_without_ping_pong() {
    let (mut a, mut b) = duo();
    let body = "# Hello\n\nfirst version, ünïcode ✓\n";
    a.put("notes/hello.md", body);
    until("note on b within 10s", 30, || b.has("notes/hello.md", body));

    // An operator edits seconds after a note arrives, not within the same round.
    quiet(&mut a, &mut b);
    let edited = format!("{body}added on b\n");
    b.put("notes/hello.md", &edited);
    until("edit back on a", 30, || a.has("notes/hello.md", &edited));

    quiet(&mut a, &mut b);
    // The first host tick after a connection runs one "reconnected" round (production tick: 15 s); it is not an echo.
    let first_tick = a.joined.unwrap() + Duration::from_secs(17);
    until("past the first host tick", 30, || Instant::now() >= first_tick);
    quiet(&mut a, &mut b);
    let (sa, sb) = (a.stats(), b.stats());
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        let (na, nb) = (a.stats(), b.stats());
        assert!(na == sa && nb == sb, "another round or notice after both were in sync: a {sa} -> {na}, b {sb} -> {nb} after {:?} of the watch", Duration::from_secs(10) - (end - Instant::now()));
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(a.conflict_copies().is_empty() && b.conflict_copies().is_empty());
    assert_eq!(a.notes(), b.notes());
}

/// AC2 (rename, delete): a rename is delete + create; both arrive within the window.
#[test]
fn rename_and_delete_reach_the_peer() {
    let (mut a, mut b) = duo();
    for i in 0..4 {
        a.put(&format!("keep{i}.md"), format!("keep {i}"));
    }
    a.put("old.md", "to be renamed");
    until("seed on b", 30, || b.has("old.md", "to be renamed") && b.has("keep3.md", "keep 3"));
    quiet(&mut a, &mut b);
    std::fs::rename(a.vault.join("old.md"), a.vault.join("new name.md")).unwrap();
    until("rename on b", 30, || b.has("new name.md", "to be renamed") && b.get("old.md").is_none());
    a.rm("keep0.md");
    until("delete on b", 30, || b.get("keep0.md").is_none());
}

/// A binary attachment of a few MB arrives byte for byte.
#[test]
fn attachment_transfers_intact() {
    let (a, b) = duo();
    let png = blob(4 * 1024 * 1024 + 123, 42);
    a.put("attachments/pic.png", &png);
    a.put("with-image.md", "![[pic.png]]\n");
    until("attachment on b", 40, || b.has("attachments/pic.png", &png) && b.has("with-image.md", "![[pic.png]]\n"));
}

/// AC4: edits to different places of one note, made while B is off, merge into one file.
#[test]
fn offline_edits_merge_on_reconnect() {
    let (mut a, mut b) = duo();
    a.put("plan.md", lines(12));
    until("base on b", 30, || b.has("plan.md", lines(12)));
    quiet(&mut a, &mut b);

    b.set_config(json!({ "enabled": false }));
    until("b off", 30, || b.status()["state"] == json!("Off"));
    let top = lines(12).replacen("line 2\n", "line 2 changed on a\n", 1);
    let bottom = lines(12).replacen("line 11\n", "line 11 changed on b\n", 1);
    a.put("plan.md", &top);
    b.put("plan.md", &bottom);
    b.set_config(json!({ "enabled": true }));
    let merged = lines(12).replacen("line 2\n", "line 2 changed on a\n", 1).replacen("line 11\n", "line 11 changed on b\n", 1);
    until("merged on both", 60, || a.has("plan.md", &merged) && b.has("plan.md", &merged));
    assert!(a.conflict_copies().is_empty() && b.conflict_copies().is_empty(), "a clean merge leaves no copy");
}

/// AC5: both sides change the same line: both texts survive, one as a conflict copy, no markers.
#[test]
fn overlapping_edits_keep_both() {
    let (mut a, mut b) = duo();
    a.put("plan.md", lines(8));
    until("base on b", 30, || b.has("plan.md", lines(8)));
    quiet(&mut a, &mut b);

    b.set_config(json!({ "enabled": false }));
    until("b off", 30, || b.status()["state"] == json!("Off"));
    let (va, vb) = (lines(8).replacen("line 4\n", "line 4 from a\n", 1), lines(8).replacen("line 4\n", "line 4 from b\n", 1));
    a.put("plan.md", &va);
    b.put("plan.md", &vb);
    b.set_config(json!({ "enabled": true }));
    until("a conflict copy on both", 60, || a.conflict_copies().len() == 1 && b.conflict_copies().len() == 1);
    quiet(&mut a, &mut b);
    assert_eq!(a.notes(), b.notes(), "both vaults end identical");
    let copy = a.conflict_copies().remove(0);
    let re = |s: &str| s.starts_with("plan (conflict ") && s.ends_with(").md");
    assert!(re(&copy), "documented name `<stem> (conflict <device> <stamp>).md`: {copy}");
    let all: Vec<String> = a.notes().values().map(|b| String::from_utf8_lossy(b).into_owned()).collect();
    assert!(all.iter().any(|t| t.contains("line 4 from a")) && all.iter().any(|t| t.contains("line 4 from b")), "nothing lost: {all:?}");
    assert!(all.iter().all(|t| !t.contains("<<<<") && !t.contains(">>>>")), "no merge markers");
    let listed = a.rpc("notes_sync.conflicts", json!({})).unwrap();
    assert!(listed.to_string().contains("conflict"), "conflicts RPC lists the copy: {listed}");
}

/// AC6 + AC7: a delete reaches B and the old file is in B's versions; an edit made meanwhile beats a delete.
#[test]
fn delete_reaches_peer_with_history_and_edit_beats_delete() {
    let (mut a, mut b) = duo();
    for i in 0..4 {
        a.put(&format!("f{i}.md"), format!("body {i}"));
    }
    until("seed on b", 30, || b.has("f3.md", "body 3"));
    quiet(&mut a, &mut b);

    a.rm("f0.md");
    until("delete on b", 30, || b.get("f0.md").is_none());
    assert!(b.versions_hold("f0.md", b"body 0"), "the deleted file is in B's version history");

    b.set_config(json!({ "enabled": false }));
    until("b off", 30, || b.status()["state"] == json!("Off"));
    a.rm("f1.md");
    b.put("f1.md", "body 1, edited on b");
    b.set_config(json!({ "enabled": true }));
    until("edit survives on both", 60, || a.has("f1.md", "body 1, edited on b") && b.has("f1.md", "body 1, edited on b"));
}

/// Nine of ten notes removed on A: B holds, a smaller count does not release it, the shown count does.
#[test]
fn mass_delete_waits_for_confirm() {
    let (mut a, mut b) = duo();
    for i in 0..10 {
        a.put(&format!("m{i}.md"), format!("note {i}"));
    }
    // Asked for: macOS can report file changes later than any limit here, and this test is not about the watcher.
    b.rpc("notes_sync.sync_now", json!({})).unwrap();
    until("ten on b", 20, || (0..10).all(|i| b.has(&format!("m{i}.md"), format!("note {i}"))));
    quiet(&mut a, &mut b);
    for i in 1..10 {
        a.rm(&format!("m{i}.md"));
    }
    b.rpc("notes_sync.sync_now", json!({})).unwrap();
    until("b shows the held count", 30, || b.device(&a)["needs_delete_confirm"] == json!(9));
    assert!((0..10).all(|i| b.get(&format!("m{i}.md")).is_some()), "nothing deleted yet");

    let a_spki = a.spki.clone();
    // A count smaller than the one shown is not a confirmation (it may be refused or hold again).
    let _ = b.rpc("notes_sync.confirm_deletes", json!({ "spki_hash": a_spki, "count": 3 }));
    never("a smaller count applied the delete", 6, || (1..10).any(|i| b.get(&format!("m{i}.md")).is_none()));
    assert_eq!(b.device(&a)["needs_delete_confirm"], json!(9), "still held with the real count");

    b.rpc("notes_sync.confirm_deletes", json!({ "spki_hash": a_spki, "count": 9 })).unwrap();
    until("nine deleted on b", 30, || (1..10).all(|i| b.get(&format!("m{i}.md")).is_none()));
    assert!(b.has("m0.md", "note 0"));
    assert!((1..10).all(|i| b.versions_hold(&format!("m{i}.md"), format!("note {i}").as_bytes())), "deleted notes are in B's versions");
    assert_eq!(b.device(&a)["needs_delete_confirm"], Value::Null);
}

/// AC10: dot-files, `.obsidian/`, `.smart-env/`, `.trash/` and symlinks never travel, in either direction.
#[test]
fn dot_and_obsidian_files_never_arrive() {
    let (mut a, mut b) = duo();
    b.put(".b-secret", "b only");
    b.put("deep/.hidden.md", "b hidden");
    a.put(".hidden.md", "hidden");
    a.put("sub/.dot", "dot");
    a.put(".obsidian/workspace.json", "{\"a\":true}");
    a.put(".smart-env/multi/x.ajson", "embeddings");
    a.put(".trash/gone.md", "trash");
    std::os::unix::fs::symlink("real.md", a.vault.join("alias.md")).unwrap();
    a.put("real.md", "real");
    until("real note on b", 20, || b.has("real.md", "real"));
    // A second, later round: the excluded files must not show up in it either.
    std::thread::sleep(Duration::from_secs(3));
    a.put("sentinel.md", "last");
    until("sentinel on b", 20, || b.has("sentinel.md", "last"));
    quiet(&mut a, &mut b);
    let bv = b.everything();
    for bad in [".hidden.md", "sub/.dot", ".obsidian/workspace.json", ".smart-env/multi/x.ajson", ".trash/gone.md", "alias.md"] {
        assert!(!bv.contains_key(bad), "{bad} travelled to B");
    }
    assert_eq!(b.text(".obsidian/app.json").as_deref(), Some("{\"own\":\"mac-b\"}"), "B's own .obsidian is untouched");
    let av = a.everything();
    for bad in [".b-secret", "deep/.hidden.md"] {
        assert!(!av.contains_key(bad), "{bad} travelled to A");
    }
    assert!(b.get(".b-secret").is_some(), "B keeps its own dot-files");
}

/// AC3: with B on a 5 minute interval a change on A is not pulled on its own; `sync_now` pulls it at once.
#[test]
fn interval_mode_waits_and_sync_now_forces() {
    let (mut a, mut b) = (Node::start("mac-a"), Node::start("mac-b"));
    pair(&mut a, &mut b);
    a.put("first.md", "one");
    enable(&mut a, json!("Realtime"));
    enable(&mut b, json!({ "Interval": 5 }));
    join(&mut a, &mut b);
    until("first sync (a never-synced interval device is due)", 40, || b.has("first.md", "one"));
    quiet(&mut a, &mut b);
    a.put("second.md", "two");
    until("a told b", 20, || a.stats()["changed_sent"].as_u64().unwrap_or(0) >= 1);
    never("interval device pulled before its interval", 12, || b.get("second.md").is_some());
    b.rpc("notes_sync.sync_now", json!({})).unwrap();
    until("sync_now pulls it", 30, || b.has("second.md", "two"));
}

/// Two Manual devices stay apart on their own; `sync_now` on A alone also makes B pull from A.
#[test]
fn sync_now_on_a_manual_device_makes_a_manual_peer_pull() {
    let (mut a, mut b) = manual_duo();
    a.put("push.md", "from a");
    never("a manual device pulled without being asked", 6, || b.get("push.md").is_some());
    a.rpc("notes_sync.sync_now", json!({})).unwrap();
    until("b pulled after a's sync now", 30, || b.has("push.md", "from a"));
    assert_eq!(b.stats()["pull_now_received"], json!(1), "the pull request arrived once");
}

/// A `changed` notice is for Realtime devices only: a Manual one ignores it.
#[test]
fn changed_notice_does_not_move_a_manual_device() {
    let (mut a, mut b) = (Node::start("mac-a"), Node::start("mac-b"));
    pair(&mut a, &mut b);
    enable(&mut a, json!("Realtime"));
    enable(&mut b, json!("Manual"));
    join(&mut a, &mut b);
    a.put("notice.md", "x");
    until("b got the notice", 20, || b.stats()["changed_received"].as_u64().unwrap_or(0) >= 1);
    never("a manual device pulled on a notice", 8, || b.get("notice.md").is_some());
    assert_eq!(b.stats()["pull_now_received"], json!(0), "a notice is not a pull request");
}

/// Negative control: B has taken A out of its group, so A's pull request gets nothing.
#[test]
fn pull_now_from_a_device_outside_the_group_is_refused() {
    let (mut a, mut b) = manual_duo();
    let a_spki = a.spki.clone();
    b.set_device(&a_spki, false, &[]);
    let rounds = b.stats()["rounds"].clone();
    a.put("out.md", "no");
    a.rpc("notes_sync.sync_now", json!({})).unwrap();
    never("b pulled from a device it removed", 8, || b.get("out.md").is_some() || b.stats()["rounds"] != rounds);
    assert_eq!(b.stats()["pull_now_received"], json!(0), "the request was turned away before it was counted");
}

/// Negative control: with sync off on B nothing is pulled, and A's `sync_now` still succeeds.
#[test]
fn pull_now_to_a_device_with_sync_off_does_nothing() {
    let (mut a, mut b) = manual_duo();
    b.set_config(json!({ "enabled": false }));
    a.put("off.md", "no");
    a.rpc("notes_sync.sync_now", json!({})).unwrap();
    never("b pulled with sync off", 8, || b.get("off.md").is_some());
    assert_eq!(b.stats()["pull_now_received"], json!(0));
}

/// Negative control: a held mass delete is not released, nor retried, by the peer's pull request.
#[test]
fn pull_now_does_not_release_a_held_mass_delete() {
    let (mut a, mut b) = manual_duo();
    for i in 0..10 {
        a.put(&format!("m{i}.md"), format!("note {i}"));
    }
    a.rpc("notes_sync.sync_now", json!({})).unwrap();
    until("ten on b", 30, || (0..10).all(|i| b.has(&format!("m{i}.md"), format!("note {i}"))));
    // A only deletes what it knows B holds: it pulls once more to adopt the common base.
    stay_settled_rounds(&mut b);
    a.rpc("notes_sync.sync_now", json!({})).unwrap();
    stay_settled_rounds(&mut a);
    for i in 1..10 {
        a.rm(&format!("m{i}.md"));
    }
    // A serves a cached scan for a moment, so B asks again until it sees the deletes.
    until("b holds the deletes", 30, || {
        b.rpc("notes_sync.sync_now", json!({})).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        b.device(&a)["needs_delete_confirm"] == json!(9)
    });
    stay_settled_rounds(&mut b);
    let rounds = b.stats()["rounds"].clone();
    a.rpc("notes_sync.sync_now", json!({})).unwrap();
    until("the pull request reached b", 20, || b.stats()["pull_now_received"].as_u64().unwrap_or(0) >= 1);
    never("a pull request released or re-ran the held round", 8, || (1..10).any(|i| b.get(&format!("m{i}.md")).is_none()) || b.stats()["rounds"] != rounds);
    assert_eq!(b.device(&a)["needs_delete_confirm"], json!(9));
}

/// AC11: a local edit on the passive side claims; both statuses agree on who is active; the role moves with the next edit.
#[test]
fn active_device_follows_the_last_local_edit() {
    let (mut a, mut b) = duo();
    a.put("x.md", "x1");
    until("x on b", 30, || b.has("x.md", "x1"));
    until("a is active on both", 20, || {
        let (sa, sb) = (a.status(), b.status());
        sa["active"] == json!("mac-a") && sa["this_is_active"] == json!(true) && sb["active"] == json!("mac-a") && sb["this_is_active"] == json!(false)
    });
    b.put("y.md", "y1");
    until("b is active on both", 20, || {
        let (sa, sb) = (a.status(), b.status());
        sb["active"] == json!("mac-b") && sb["this_is_active"] == json!(true) && sa["active"] == json!("mac-b") && sa["this_is_active"] == json!(false)
    });
    until("y on a", 30, || a.has("y.md", "y1"));
    assert_eq!(b.status()["claim_confirmed"], json!(true), "the claim was acknowledged by the peer");
}

/// AC8: switching a device off on one side ends the exchange at once, in both directions.
#[test]
fn switching_a_device_off_stops_sync_at_once() {
    let (mut a, mut b) = duo();
    a.put("pre.md", "before");
    until("pre on b", 30, || b.has("pre.md", "before"));
    quiet(&mut a, &mut b);
    let a_spki = a.spki.clone();
    b.set_device(&a_spki, false, &[]);

    let sb = b.stats();
    a.put("after.md", "after");
    b.put("from-b.md", "from b");
    never("anything crossed after the switch", 10, || b.get("after.md").is_some() || a.get("from-b.md").is_some());
    assert_eq!(b.stats()["changed_received"], sb["changed_received"], "B did not even hear A");
    assert_eq!(b.stats()["rounds"], sb["rounds"], "B ran no round");
    let dev = b.device(&a);
    assert_eq!(dev["in_group"], json!(false));
    until("a sees the refusal", 30, || a.device(&b)["connection"] != json!("Direct"));
}

/// AC8: removing the bridge peer on A: B's requests are refused and nothing arrives on A.
#[test]
fn revoking_the_bridge_peer_stops_sync() {
    let (mut a, mut b) = duo();
    a.put("pre.md", "before");
    until("pre on b", 30, || b.has("pre.md", "before"));
    quiet(&mut a, &mut b);
    let b_spki = b.spki.clone();
    a.rpc("bridge.revoke_peer", json!({ "spkiHash": b_spki })).unwrap();
    b.put("late.md", "after revoke");
    never("a revoked peer delivered a note", 12, || a.get("late.md").is_some());
    assert!(a.device(&b).is_null() || a.device(&b)["in_group"] != json!(true));
    until("b is told no", 30, || {
        let d = b.device(&a);
        d["connection"] != json!("Direct") || d["last_error"].is_string()
    });
}

/// AC8 (negative control for the allow-list): a bridge peer that is not in the group gets nothing and gives nothing.
#[test]
fn paired_but_not_in_group_is_refused() {
    let (mut a, b) = duo();
    let mut c = Node::start("mac-c");
    pair(&mut c, &mut a);
    a.put("a-private.md", "for the group only");
    c.put("c-note.md", "from the stranger");
    enable(&mut c, json!("Realtime"));
    let (addr_a, a_spki) = (a.loopback(), a.spki.clone());
    c.set_device(&a_spki, true, &[addr_a]);
    until("a note reached b", 20, || b.has("a-private.md", "for the group only"));
    never("the stranger took or gave a note", 12, || c.get("a-private.md").is_some() || a.get("c-note.md").is_some() || b.get("c-note.md").is_some());
    let d = c.device(&a);
    assert_ne!(d["connection"], json!("Direct"), "the stranger is not connected: {d}");
    assert_eq!(c.notes().keys().collect::<Vec<_>>(), ["c-note.md"]);
}

/// A killed daemon comes back and the pair converges: nothing duplicated, no conflict copies.
#[test]
fn restart_resumes_without_duplicates() {
    let (mut a, mut b) = duo();
    a.put("one.md", "1");
    until("one on b", 30, || b.has("one.md", "1"));
    quiet(&mut a, &mut b);
    let old_pid = b.pid();
    b.restart();
    assert_ne!(old_pid, b.pid());
    a.put("two.md", "2");
    b.put("three.md", "3");
    until("converged after the restart", 120, || a.has("three.md", "3") && b.has("two.md", "2"));
    quiet(&mut a, &mut b);
    let want: Vec<&str> = vec!["one.md", "three.md", "two.md"];
    assert_eq!(a.notes().keys().map(String::as_str).collect::<Vec<_>>(), want);
    assert_eq!(a.notes(), b.notes());
    assert!(a.conflict_copies().is_empty() && b.conflict_copies().is_empty());
}

/// AC14: two different non-empty vaults end as the union; nothing is deleted.
#[test]
fn first_sync_of_two_full_vaults_deletes_nothing() {
    let (mut a, mut b) = (Node::start("mac-a"), Node::start("mac-b"));
    pair(&mut a, &mut b);
    for i in 0..6 {
        a.put(&format!("a{i}.md"), format!("from a {i}"));
        b.put(&format!("b{i}.md"), format!("from b {i}"));
    }
    enable(&mut a, json!("Realtime"));
    enable(&mut b, json!("Realtime"));
    join(&mut a, &mut b);
    until("union on both", 40, || a.notes().len() == 12 && b.notes().len() == 12);
    quiet(&mut a, &mut b);
    assert_eq!(a.notes(), b.notes());
    assert_eq!(a.notes().len(), 12);
}

/// AC1 (disabled again): turning sync off closes the endpoint of that daemon.
#[test]
fn disabling_sync_closes_the_endpoint() {
    let (mut a, b) = duo();
    assert!(!a.udp_sockets().is_empty() && !b.udp_sockets().is_empty());
    // LAN discovery is an opt-in: a default config never holds the mDNS port.
    for n in [&a, &b] {
        assert!(!n.udp_sockets().iter().any(|l| l.contains(":5353")), "default config holds no mDNS socket: {:?}", n.udp_sockets());
    }
    a.set_config(json!({ "enabled": false }));
    until("a has no UDP socket", 30, || a.udp_sockets().is_empty());
    assert!(!b.udp_sockets().is_empty(), "the other daemon is not affected");
}

/// Local mode, no address typed on either side: the two daemons find each other over mDNS and sync.
#[test]
fn devices_with_no_address_typed_find_each_other_over_mdns() {
    if !multicast_interface() {
        eprintln!("SKIPPED devices_with_no_address_typed_find_each_other_over_mdns: no multicast-capable interface");
        return;
    }
    let (mut a, mut b) = (Node::start("mac-a"), Node::start("mac-b"));
    pair(&mut a, &mut b);
    enable_lan(&mut a, json!("Realtime"));
    enable_lan(&mut b, json!("Realtime"));
    if a.lan_discovery_off() || b.lan_discovery_off() {
        eprintln!("SKIPPED devices_with_no_address_typed_find_each_other_over_mdns: mDNS could not start here (the daemon reported discovery off)");
        return;
    }
    let (sa, sb) = (a.spki.clone(), b.spki.clone());
    a.set_device(&sb, true, &[]);
    b.set_device(&sa, true, &[]);
    until("connected with no address typed", 60, || a.device(&b)["connection"] == json!("Direct") && b.device(&a)["connection"] == json!("Direct"));
    a.put("lan.md", "found by name");
    until("note on b", 30, || b.has("lan.md", "found by name"));
}

/// The switch is reported, runs only when asked for, and closes the mDNS socket again when turned off.
#[test]
fn lan_discovery_switch_opens_and_closes_the_mdns_socket() {
    let mut a = Node::start("mac-a");
    let mdns = |n: &Node| n.udp_sockets().iter().any(|l| l.contains(":5353"));
    enable(&mut a, json!("Manual"));
    let st = a.status();
    assert_eq!((&st["lan_discovery"], &st["lan_discovery_running"]), (&json!(false), &json!(false)), "{st}");
    assert!(!mdns(&a), "off by default: {:?}", a.udp_sockets());
    a.set_config(json!({ "lan_discovery": true }));
    until("endpoint back up", 20, || a.status()["state"] == json!("Idle"));
    let st = a.status();
    assert_eq!(st["lan_discovery"], json!(true), "the configured value is reported");
    if !multicast_interface() || a.lan_discovery_off() {
        eprintln!("mDNS socket assertions skipped: no multicast interface, or the daemon reported discovery off");
        assert_eq!(st["lan_discovery_running"], json!(false), "configured on but not running is reported as such: {st}");
    } else {
        assert_eq!(st["lan_discovery_running"], json!(true), "{st}");
        assert!(mdns(&a), "switched on: {:?}", a.udp_sockets());
    }
    a.set_config(json!({ "lan_discovery": false }));
    until("endpoint back up", 20, || a.status()["state"] == json!("Idle"));
    until("mdns socket closed", 30, || !mdns(&a));
    let st = a.status();
    assert_eq!((&st["lan_discovery"], &st["lan_discovery_running"]), (&json!(false), &json!(false)), "{st}");
    assert!(!a.udp_sockets().is_empty(), "the sync endpoint itself still runs");
}

/// Three devices, one edit: all converge, and the counters stop growing (no notice loops around the triangle).
#[test]
fn three_devices_converge_and_settle() {
    let (mut a, mut b, mut c) = (Node::start("mac-a"), Node::start("mac-b"), Node::start("mac-c"));
    pair(&mut a, &mut b);
    pair(&mut c, &mut a);
    pair(&mut b, &mut c);
    for n in [&mut a, &mut b, &mut c] {
        enable(n, json!("Realtime"));
    }
    join(&mut a, &mut b);
    join(&mut a, &mut c);
    join(&mut b, &mut c);
    a.put("tri.md", "one edit");
    until("note on b and c", 30, || b.has("tri.md", "one edit") && c.has("tri.md", "one edit"));
    quiet_all(&mut [&mut a, &mut b, &mut c]);
    // Past the first host tick, whose "reconnected" round is not an echo.
    let first_tick = a.joined.unwrap() + Duration::from_secs(17);
    until("past the first host tick", 30, || Instant::now() >= first_tick);
    quiet_all(&mut [&mut a, &mut b, &mut c]);
    stay_settled("one edit on three devices", &mut [&mut a, &mut b, &mut c], 10);
    assert_eq!((a.notes(), b.notes()), (b.notes(), c.notes()));
    assert!(a.conflict_copies().is_empty() && b.conflict_copies().is_empty() && c.conflict_copies().is_empty());
}

/// A conflict copy and a delete each end in rest: after either, the counters stop growing.
#[test]
fn conflict_copy_and_delete_settle() {
    let (mut a, mut b) = duo();
    a.put("plan.md", lines(8));
    a.put("gone.md", "to be deleted");
    until("base on b", 30, || b.has("plan.md", lines(8)) && b.has("gone.md", "to be deleted"));
    quiet_all(&mut [&mut a, &mut b]);

    b.set_config(json!({ "enabled": false }));
    until("b off", 30, || b.status()["state"] == json!("Off"));
    a.put("plan.md", lines(8).replacen("line 4\n", "line 4 from a\n", 1));
    b.put("plan.md", lines(8).replacen("line 4\n", "line 4 from b\n", 1));
    b.set_config(json!({ "enabled": true }));
    let back = Instant::now();
    until("a conflict copy on both", 60, || a.conflict_copies().len() == 1 && b.conflict_copies().len() == 1);
    // B's reconnect brings one "reconnected" round at the next host tick; it is not an echo.
    until("past the first host tick", 30, || back.elapsed() > Duration::from_secs(17));
    quiet_all(&mut [&mut a, &mut b]);
    stay_settled("the conflict copy", &mut [&mut a, &mut b], 10);

    a.rm("gone.md");
    until("delete on b", 30, || b.get("gone.md").is_none());
    quiet_all(&mut [&mut a, &mut b]);
    stay_settled("the delete", &mut [&mut a, &mut b], 10);
    assert_eq!(a.notes(), b.notes());
    assert_eq!(a.conflict_copies().len(), 1, "the one copy, not more");
}
