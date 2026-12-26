//! Against a server on this Mac with a tiny stand-in archive. Each fixture is right in everything but the one thing its test is about,
//! and the test names the failure it wants: what another protection would say does not pass.
//!
//! The real thing, 200 MB from nodejs.org and npm (`the_real_node_and_pi`): from `native/`, with D = a new empty folder,
//! `mkdir "$D/home" && env HOME="$D/home" PATH=/usr/bin:/bin SHELL=/bin/sh MUYA_TEST_OWN_NODE="$D/pi" <the test program> --ignored the_real_node_and_pi`.

use super::super::pi_setup::{PiHome, PiSetup, VERSION};
use super::*;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const V: &str = "26.15.1";
const TOP: &str = "node-v26.15.1-darwin-arm64";

/// One member of a tar file: name, type, rights, content or the target of a link.
fn member(name: &str, kind: u8, mode: u32, content: &str) -> Vec<u8> {
    let mut h = vec![0u8; 512];
    let mut put = |at: usize, text: &str| h[at..at + text.len()].copy_from_slice(text.as_bytes());
    let link = kind == b'1' || kind == b'2';
    put(0, name);
    put(100, &format!("{mode:07o}"));
    put(108, "0000000");
    put(116, "0000000");
    put(124, &format!("{:011o}", if link { 0 } else { content.len() }));
    put(136, "00000000000");
    put(148, "        ");
    put(156, std::str::from_utf8(&[kind]).unwrap());
    if link {
        put(157, content);
    }
    put(257, "ustar\u{0}00");
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    if !link {
        h.extend_from_slice(content.as_bytes());
        h.resize(h.len().div_ceil(512) * 512, 0);
    }
    h
}

/// A Node.js that knows its version and starts scripts, with an npm whose first line would fail and which writes a stand-in Pi.
fn archive(extra: &[Vec<u8>]) -> Vec<u8> {
    let node = format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo v{V}; exit 0; }}\nexec /bin/sh \"$@\"\n");
    let npm = format!("#!/usr/bin/false\n[ \"$1\" = ci ] || exit 1\necho x > \"$npm_config_cache.seen\"\nd=node_modules/@earendil-works/pi-coding-agent/dist/bundle\nmkdir -p $d; echo 'echo {VERSION}' > $d/cli.js\n");
    let own = |p: &str| format!("{TOP}/{p}");
    let mut tar = [
        member(&own(""), b'5', 0o755, ""),
        member(&own("bin/node"), b'0', 0o755, &node),
        member(&own("include/node/node.h"), b'0', 0o644, "large"),
        member(&own("lib/node_modules/npm/bin/npm-cli.js"), b'0', 0o755, &npm),
        member(&own("bin/npm"), b'2', 0o755, "../lib/node_modules/npm/bin/npm-cli.js"),
    ]
    .concat();
    tar.extend(extra.concat());
    tar.resize(tar.len() + 1024, 0);
    tar
}

struct Server {
    url: String,
    asked: Arc<AtomicUsize>,
    first_line: Arc<Mutex<String>>,
}

fn serve(answer: impl Fn(&mut TcpStream) + Send + 'static) -> Server {
    let on = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/node.tar.xz", on.local_addr().unwrap());
    let (asked, first_line) = (Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(String::new())));
    let (n, line) = (asked.clone(), first_line.clone());
    std::thread::spawn(move || {
        for mut s in on.incoming().flatten() {
            n.fetch_add(1, Ordering::SeqCst);
            let mut head = BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok);
            *line.lock().unwrap() = head.next().unwrap_or_default();
            head.find(String::is_empty);
            answer(&mut s);
        }
    });
    Server { url, asked, first_line }
}

fn ok(body: Vec<u8>) -> impl Fn(&mut TcpStream) + Send + 'static {
    move |s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n", body.len());
        let _ = s.write_all(&body);
    }
}

fn release(url: &str, body: &[u8]) -> Release {
    let sha256 = Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
    Release { version: V, url: url.into(), sha256, bytes: body.len() as u64, mb: 1, limit: Duration::from_secs(20), signed: |_| true }
}

const QUIET: Job = Job { stop: &|| false, running: &|_| {} };

fn get(r: &Release, env: &[(&str, &str)]) -> (Result<Found, Fail>, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let got = install(r, d.path(), &env, &QUIET);
    let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, if got.is_ok() { vec!["node-v26.15.1"] } else { vec![] }, "all or nothing");
    (got, d)
}

fn fails(r: &Release) -> Fail {
    get(r, &[]).0.unwrap_err()
}

#[test]
fn a_good_download_is_installed_and_private() {
    let body = archive(&[]);
    let s = serve(ok(body.clone()));
    let (got, d) = get(&release(&s.url, &body), &[]);
    let got = got.unwrap();
    assert_eq!((got.node.as_str(), got.own), (&*d.path().join("node-v26.15.1/bin/node").to_string_lossy(), Some((26, 15, 1))));
    let home = d.path().join("node-v26.15.1");
    assert_eq!(std::fs::metadata(&home).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(npm_for(&got.node, "").is_some() && !home.join("include").exists());
}

#[test]
fn a_changed_file_is_refused() {
    let body = archive(&[]);
    let mut other = body.clone();
    // In the content of the headers file: the archive itself is still fine.
    let at = other.windows(5).position(|w| w == b"large").unwrap();
    other[at] = b'L';
    let s = serve(ok(other));
    assert_eq!(fails(&release(&s.url, &body)), Fail::Hash);
}

#[test]
fn a_file_that_ends_early_is_refused() {
    let body = archive(&[]);
    let short = body[..body.len() - 512].to_vec();
    // The server says nothing about the length, so only the count can tell.
    let s = serve(move |s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n");
        let _ = s.write_all(&short);
    });
    assert_eq!(fails(&release(&s.url, &body)), Fail::Broken);
}

#[test]
fn a_file_over_the_limit_is_refused_before_it_ends() {
    let body = archive(&[]);
    let mut r = release("", &body);
    r.bytes -= 512;
    let sent = Arc::new(AtomicBool::new(false));
    let all = sent.clone();
    let s = serve(move |s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n");
        let _ = s.write_all(&body);
        // More follows for as long as somebody listens.
        for _ in 0..2000 {
            if s.write_all(&[0; 65536]).is_err() {
                return;
            }
        }
        all.store(true, Ordering::SeqCst);
    });
    r.url = s.url;
    assert_eq!(fails(&r), Fail::TooLarge);
    assert!(!sent.load(Ordering::SeqCst), "the rest was not taken");
}

#[test]
fn a_redirect_is_not_followed() {
    let body = archive(&[]);
    let other = serve(ok(body.clone()));
    let to = other.url.clone();
    let s = serve(move |s| {
        let _ = write!(s, "HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    });
    assert_eq!(fails(&release(&s.url, &body)), Fail::Redirect);
    assert_eq!(other.asked.load(Ordering::SeqCst), 0);
}

#[test]
fn a_slow_server_and_an_error_end_the_download() {
    let body = archive(&[]);
    let s = serve(|s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
        while s.write_all(b"x").is_ok() {
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let mut r = release(&s.url, &body);
    r.limit = Duration::from_millis(700);
    let from = Instant::now();
    assert_eq!(fails(&r), Fail::Slow);
    assert!(from.elapsed() < Duration::from_secs(5));
    let s = serve(|s| {
        let _ = s.write_all(b"HTTP/1.1 503 No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    });
    assert_eq!(fails(&release(&s.url, &body)), Fail::Status(503));
}

#[test]
fn cancel_ends_a_download() {
    let s = serve(|s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\nx");
        std::thread::sleep(Duration::from_secs(10));
    });
    let d = tempfile::tempdir().unwrap();
    let from = Instant::now();
    let stop = || from.elapsed() > Duration::from_millis(500);
    let got = install(&release(&s.url, &archive(&[])), d.path(), &HashMap::new(), &Job { stop: &stop, running: &|_| {} });
    assert_eq!(got, Err(Fail::Cancelled));
    assert!(from.elapsed() < Duration::from_millis(1500) && std::fs::read_dir(d.path()).unwrap().next().is_none());
}

#[test]
fn an_archive_that_reaches_outside_is_refused_before_it_is_unpacked() {
    let own = |p: &str| format!("{TOP}/{p}");
    let cases = [
        ("..", member(&own("../../out"), b'0', 0o644, "x")),
        ("absolute", member("/private/tmp/muya-pi-node-test", b'0', 0o644, "x")),
        ("another folder", member("other/file", b'0', 0o644, "x")),
        ("a link up", member(&own("bin/up"), b'2', 0o755, "../../../etc")),
        ("an absolute link", member(&own("bin/abs"), b'2', 0o755, "/etc/hosts")),
        ("a link that turns back later", member(&own("bin/turn"), b'2', 0o755, "../lib/../../../etc")),
        ("a member below a link", [member(&own("lib/x/up"), b'2', 0o755, "../.."), member(&own("lib/x/up/q"), b'2', 0o755, "../../../etc")].concat()),
        ("a hard link", member(&own("bin/hard"), b'1', 0o755, "/etc/hosts")),
        ("a hard link inside", member(&own("bin/hard"), b'1', 0o755, &own("bin/node"))),
        ("a pipe", member(&own("bin/pipe"), b'6', 0o644, "")),
        ("special rights", member(&own("bin/suid"), b'0', 0o4755, "x")),
        ("an odd name", member(&own("bin/a b"), b'0', 0o644, "x")),
        ("a line break", member(&own("bin/a\nb"), b'0', 0o644, "x")),
    ];
    for (what, bad) in cases {
        let body = archive(&[bad]);
        let s = serve(ok(body.clone()));
        let mut r = release(&s.url, &body);
        // Unpacked, this one would go through.
        r.signed = |_| panic!("it was unpacked");
        assert_eq!(fails(&r), Fail::Archive, "{what}");
    }
    let inside = archive(&[member(&own("lib/l"), b'2', 0o755, "../bin/node")]);
    let s = serve(ok(inside.clone()));
    get(&release(&s.url, &inside), &[]).0.unwrap();
}

#[test]
fn only_a_program_signed_by_the_nodejs_foundation_counts() {
    let body = archive(&[]);
    let s = serve(ok(body.clone()));
    let mut r = release(&s.url, &body);
    r.signed = by_nodejs;
    assert_eq!(fails(&r), Fail::Signature);
    // Signed, and unchanged since, but by Apple.
    assert!(!by_nodejs(Path::new("/bin/ls")));
    let d = tempfile::tempdir().unwrap();
    let own = d.path().join("node");
    std::fs::copy("/bin/ls", &own).unwrap();
    let signed = std::process::Command::new("/usr/bin/codesign").args(["-f", "-s", "-", "-i", "node"]).arg(&own).output().unwrap();
    assert!(signed.status.success() && !by_nodejs(&own), "signed by nobody");
    let pinned = Release::pinned();
    assert!(!(pinned.signed)(&own) && pinned.url.starts_with("https://nodejs.org/dist/"));
}

#[test]
fn a_node_of_another_version_is_refused() {
    let body = archive(&[]);
    let s = serve(ok(body.clone()));
    let mut r = release(&s.url, &body);
    r.version = "26.15.2";
    // The folder in the archive has the other version too.
    assert_eq!(fails(&r), Fail::Archive);
    let node = member("node-v26.15.2-darwin-arm64/bin/node", b'0', 0o755, "#!/bin/sh\necho v26.15.1\n");
    let body = [node, vec![0; 1024]].concat();
    let s = serve(ok(body.clone()));
    let r = Release { version: "26.15.2", ..release(&s.url, &body) };
    assert!(matches!(fails(&r), Fail::Start(_)));
}

#[test]
fn the_shells_proxy_is_used_and_named_without_its_password() {
    let body = archive(&[]);
    let proxy = serve(ok(body.clone()));
    let at = proxy.url.trim_end_matches("/node.tar.xz").to_string();
    // A name that only the proxy could know.
    let r = release("http://node.example.test/node.tar.xz", &body);
    get(&r, &[("https_proxy", &at), ("HTTPS_PROXY", "http://127.0.0.1:1")]).0.unwrap();
    assert_eq!(*proxy.first_line.lock().unwrap(), "GET http://node.example.test/node.tar.xz HTTP/1.1");
    let direct = serve(ok(body.clone()));
    get(&release(&direct.url, &body), &[("HTTPS_PROXY", "http://127.0.0.1:1"), ("no_proxy", "example.test, 127.0.0.1:80")]).0.unwrap();
    let f = get(&r, &[("ALL_PROXY", "http://me:secret@127.0.0.1:1/")]).0.unwrap_err(); // a made-up address; git-verify:allow
    assert_eq!(f, Fail::Offline(Some("127.0.0.1:1".into())));
    assert_eq!(get(&r, &[("ALL_PROXY", "socks5h://127.0.0.1:1")]).0.unwrap_err(), Fail::Socks);
    assert_eq!(get(&release("http://127.0.0.1:1/x", &body), &[]).0.unwrap_err(), Fail::Offline(None));
    for (no, is) in [("nodejs.org", true), (".org", true), ("*", true), ("*.nodejs.org", true), ("js.org", false), ("", false)] {
        assert_eq!(excluded("https://nodejs.org/x", no), is, "{no}");
    }
}

#[test]
fn no_text_sends_the_operator_away_for_node() {
    use Fail::*;
    for f in [Offline(None), Offline(Some("p:1".into())), Socks, Status(500), Redirect, TooLarge, Broken, Slow, Hash, Archive, Unpack("x".into()), Signature, Start("x".into()), Disk("x".into())] {
        let t = f.say();
        assert!(t.starts_with("Node.js could not be installed: ") && !t.to_lowercase().contains("from nodejs.org") && !t.contains("nstall Node"), "{t}");
    }
}

/// A folder with a stand-in `node`, and npm unless `npm` is false.
fn node(dir: &Path, says: &str, npm: bool) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    for (name, text) in [("node", says), ("npm", "exit 0")].into_iter().take(if npm { 2 } else { 1 }) {
        std::fs::write(dir.join(name), format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir.into()
}

#[test]
fn version_names_are_read() {
    for (name, v) in [("v24.1.0", Some((24, 1, 0))), ("24", Some((24, 0, 0))), ("node@22", Some((22, 0, 0))), ("lts", None), ("v27.0.0-alpha.1", None), ("1.2.3.4", None), ("", None)] {
        assert_eq!(version_in(name), v, "{name}");
    }
    assert!(new_enough("(node) a warning\nv22.19.0\n") && new_enough("v27.0.0-nightly") && !new_enough("v22.18.9") && !new_enough("24"));
}

#[test]
fn the_search_takes_the_path_first_and_then_the_newest() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let at = |p: &str, v: &str| node(&home.join(p), &format!("echo v{v}"), true);
    let shell = node(&d.path().join("shell"), "echo v23.0.0", true);
    let mut newest = vec![
        at("Library/Application Support/fnm/node-versions/v30.0.0/installation/bin", "30.0.0"),
        at(".local/share/mise/installs/node/29.0.0/bin", "29.0.0"),
        at(".asdf/installs/nodejs/28.0.0/bin", "28.0.0"),
        at(".volta/tools/image/node/27.0.0/bin", "27.0.0"),
        at(".local/share/fnm/node-versions/v26.0.0/installation/bin", "26.0.0"),
        at("n/n/versions/node/25.0.0/bin", "25.0.0"),
        at(".nvm/versions/node/v24.10.0/bin", "24.10.0"),
        at(".nvm/versions/node/v24.9.0/bin", "24.9.0"),
    ];
    for old in ["v22.18.0", "v9.0.0", "lts", "v31.0.0-rc.1"] {
        at(&format!(".nvm/versions/node/{old}/bin"), "31.0.0");
    }
    let env: HashMap<String, String> = [("PATH".into(), shell.to_string_lossy().into_owned())].into();
    let here = |p: &PathBuf| p.starts_with(d.path());
    let found: Vec<_> = places(&env, &home).into_iter().filter(here).collect();
    // n's own folder says no version, so it comes after the ones that do.
    assert_eq!(found, [vec![shell.clone()], newest.clone(), vec![home.join("n/bin")]].concat());

    let first_of = |fit: &dyn Fn(&str) -> bool| find(places(&env, &home).into_iter().filter(here).collect(), &d.path().join("pi"), fit);
    assert_eq!(first_of(&|_| true).unwrap().node, shell.join("node").to_string_lossy());
    // What the shell had is gone; the newest that runs is next, also after that one was removed by an update.
    std::fs::remove_dir_all(&shell).unwrap();
    node(&newest[0], "exit 1", true);
    newest.remove(0);
    for next in &newest {
        assert_eq!(first_of(&|_| true).unwrap().node, next.join("node").to_string_lossy());
        std::fs::remove_dir_all(next).unwrap();
    }
    assert_eq!(first_of(&|_| true), None);

    // A folder that the shell names counts instead of the usual one.
    let env = [("NVM_DIR".to_string(), d.path().join("own").to_string_lossy().into_owned())].into();
    let there = node(&d.path().join("own/versions/node/v24.0.0/bin"), "echo v24.0.0", true);
    assert_eq!(places(&env, &d.path().join("empty")).into_iter().find(here), Some(there));
}

#[test]
fn muyas_copy_is_last_and_found_even_when_others_hang() {
    let d = tempfile::tempdir().unwrap();
    let pi = d.path().join("pi");
    let hangs: Vec<_> = (0..3).map(|n| node(&d.path().join(format!("h{n}")), "sleep 60", true)).collect();
    let own = node(&pi.join("node-v26.1.0/bin"), "echo v26.1.0", true);
    let newer = node(&pi.join("node-v26.2.0/bin"), "exit 1", true);
    node(&pi.join("node.partial/bin"), "echo v99.0.0", true);
    let from = Instant::now();
    let found = find(hangs, &pi, |_| true).unwrap();
    assert!(from.elapsed() < Duration::from_secs(17), "{:?}", from.elapsed());
    assert_eq!((found.node.as_str(), found.own), (&*own.join("node").to_string_lossy(), Some((26, 1, 0))));
    node(&newer, "echo v26.2.0", true);
    assert_eq!(find(vec![], &pi, |_| true).unwrap().own, Some((26, 2, 0)));
    let theirs = node(&d.path().join("theirs"), "echo v24.0.0", false);
    assert_eq!(find(vec![theirs.clone()], &pi, |_| true).unwrap().own, None, "theirs first");
    assert_eq!(find(vec![theirs], &pi, |n| npm_for(n, "").is_some()).unwrap().own, Some((26, 2, 0)), "without npm it cannot install");
}

#[test]
fn old_copies_go_except_one_in_use() {
    let d = tempfile::tempdir().unwrap();
    let bin = |v: &str| node(&d.path().join(format!("node-v{v}/bin")), "exit 0", false);
    let (new, old, used) = (bin("26.2.0"), bin("26.1.0"), bin("26.0.0"));
    std::fs::create_dir(d.path().join("node.partial")).unwrap();
    std::fs::copy("/bin/sleep", used.join("run")).unwrap();
    let mut runs = std::process::Command::new(used.join("run")).arg("60").spawn().unwrap();
    tidy(d.path(), Some((26, 2, 0)));
    assert!(new.exists() && !old.exists() && used.exists() && d.path().join("node.partial").exists(), "a download may be running");
    runs.kill().unwrap();
    runs.wait().unwrap();
    tidy(d.path(), None);
    assert!(new.exists() && used.exists(), "without a copy that works nothing goes");
    tidy(d.path(), Some((26, 2, 0)));
    assert!(new.exists() && !used.exists());
}

fn step(setup: &Arc<PiSetup>) -> serde_json::Value {
    setup.install().unwrap();
    done(setup, 30)
}

fn done(setup: &Arc<PiSetup>, secs: u64) -> serde_json::Value {
    let end = Instant::now() + Duration::from_secs(secs);
    while !setup.status()["busy"].is_null() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
    setup.status()
}

/// The whole way of the operator, on a Mac without any Node.js.
#[test]
fn install_is_enough_without_node() {
    let d = tempfile::tempdir().unwrap();
    let body = archive(&[]);
    let s = serve(ok(body.clone()));
    let pi = d.path().join("pi");
    let theirs = d.path().join("theirs");
    let mut home = PiHome::new(&pi);
    home.1 = Some(vec![theirs.clone()]);
    let setup = PiSetup::with_release(home.clone(), release(&s.url, &body));
    let st = setup.status();
    assert!(st["node"] == false && st["error"].is_null() && st["nodeDownload"]["version"] == V, "{st}");

    let st = step(&setup);
    assert!(st["installed"] == true && st["node"] == true && st["error"].is_null() && st["nodeDownload"].is_null(), "{st}");
    let node_at = pi.join("node-v26.15.1/bin/node").to_string_lossy().into_owned();
    assert_eq!(home.command().unwrap()[0], node_at);
    let app = pi.join(format!("app-{VERSION}"));
    assert!(app.join("node_modules").is_dir() && !app.join("npm-cache").exists() && !pi.join("app.partial").exists());
    assert!(std::fs::read_dir(&app).unwrap().any(|e| e.unwrap().file_name() == "npm-cache.seen"), "npm kept its cache here");

    let path = |node: &str| home.env(node).into_iter().find(|(k, _)| k == "PATH").unwrap().1;
    assert!(!path(&node_at).contains(&*pi.to_string_lossy()) && path("/theirs/bin/node").ends_with(":/theirs/bin"), "an agent's commands do not get Muya's");

    // One of the operator's is preferred, and Muya's takes over when it disappears.
    node(&theirs, "echo v24.0.0", true);
    assert_eq!(home.command().unwrap()[0], theirs.join("node").to_string_lossy());
    std::fs::remove_dir_all(&theirs).unwrap();
    assert_eq!(home.command().unwrap()[0], node_at);

    // Nothing left: the page offers it again, and Pi is not touched.
    std::fs::remove_dir_all(pi.join("node-v26.15.1")).unwrap();
    std::fs::write(app.join("mark"), "").unwrap();
    assert!(home.command().unwrap_err().contains("Press Install Node.js"));
    let st = setup.status();
    assert!(st["installed"] == true && st["node"] == false && st["nodeDownload"]["mb"] == 1, "{st}");
    let st = step(&setup);
    assert!(st["node"] == true && st["error"].is_null() && app.join("mark").exists(), "{st}");

    // A copy from before the pin was renewed still runs Pi, and is replaced on the operator's click.
    std::fs::remove_dir_all(pi.join("node-v26.15.1")).unwrap();
    let old = node(&pi.join("node-v26.1.0/bin"), "echo v26.1.0", true);
    assert_eq!(home.command().unwrap()[0], old.join("node").to_string_lossy());
    let st = setup.status();
    assert!(st["node"] == true && st["nodeDownload"]["version"] == V, "{st}");
    let st = step(&setup);
    assert!(st["nodeDownload"].is_null() && !old.exists() && app.join("mark").exists(), "{st}");
    assert_eq!(home.command().unwrap()[0], node_at);
}

#[test]
fn a_failed_node_is_told_and_can_be_repeated() {
    let d = tempfile::tempdir().unwrap();
    let body = archive(&[]);
    let mut home = PiHome::new(&d.path().join("pi"));
    home.1 = Some(vec![]);
    let s = serve(ok(vec![b'x'; body.len()]));
    let setup = PiSetup::with_release(home, release(&s.url, &body));
    let st = step(&setup);
    assert!(st["installed"] == false && st["error"].as_str().unwrap().contains("not the one Muya expects") && st["nodeDownload"].is_object(), "{st}");
    assert_eq!(s.asked.load(Ordering::SeqCst), 1);
}

/// AC-11. See the top of this file.
#[test]
#[ignore = "downloads Node.js and Pi, 200 MB"]
fn the_real_node_and_pi() {
    let pi = PathBuf::from(std::env::var("MUYA_TEST_OWN_NODE").unwrap());
    let home = PiHome::new(&pi);
    let setup = PiSetup::new(home.clone(), || {});
    let st = setup.status();
    assert!(st["node"] == false && st["nodeDownload"]["version"] == Release::pinned().version, "a Node.js was found, so this proves nothing: {st}");
    setup.install().unwrap();
    let st = done(&setup, 900);
    assert!(st["installed"] == true && st["error"].is_null() && st["nodeDownload"].is_null(), "{st}");
    let command = home.command().unwrap();
    assert!(Path::new(&command[0]).starts_with(&pi), "{command:?}");
    let said = std::process::Command::new(&command[0]).arg("--version").output().unwrap();
    println!("{} says {}", command[0], String::from_utf8_lossy(&said.stdout).trim());
    assert!(by_nodejs(Path::new(&command[0])));
    println!("models without a sign-in: {:?}", setup.models().unwrap());
}
