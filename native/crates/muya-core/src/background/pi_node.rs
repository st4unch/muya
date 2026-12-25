//! The Node.js that Pi runs on (docs/prd-pi-own-node.md): one that is on this Mac, else the official build, which Muya downloads into
//! its own Pi folder when the operator presses Install. It is pinned by size and hash, and signed by the Node.js Foundation.

use super::pi_setup::{finish, private_dir, run};
use crate::spawn::{spawn_cloexec, Stdio};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

type Version = (u32, u32, u32);
const MIN: Version = (22, 19, 0);

pub(super) struct Release {
    pub version: &'static str,
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
    /// On the disk, for the operator.
    pub mb: u32,
    /// For the whole download.
    pub limit: Duration,
    pub signed: fn(&Path) -> bool,
}

impl Release {
    /// How to renew it: docs/prd-pi-own-node.md §7. Muya is built for arm64 only.
    pub fn pinned() -> Self {
        Self {
            version: "26.15.1",
            url: "https://nodejs.org/dist/v26.15.1/node-v26.15.1-darwin-arm64.tar.xz".into(),
            sha256: "6c0bb15defe2f5ce840456c1fbb47a9e53a5783ae6a6da0014b73bb81f0d2d20".into(),
            bytes: 30_760_312,
            mb: 165,
            limit: Duration::from_secs(15 * 60),
            signed: by_nodejs,
        }
    }

    /// The one folder in the archive.
    fn top(&self) -> String {
        format!("node-v{}-darwin-arm64", self.version)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Found {
    pub node: String,
    /// The version of Muya's own copy; None for a Node.js of the operator.
    pub own: Option<Version>,
}

impl Found {
    pub fn older_than(&self, r: &Release) -> bool {
        self.own.is_some_and(|v| Some(v) < version_in(r.version))
    }
}

/// `v24.1.0`, `24` or `node@24`; a name such as `lts` or `v27.0.0-alpha` is none.
fn version_in(name: &str) -> Option<Version> {
    let name = name.rsplit('@').next()?.trim().trim_start_matches('v');
    let mut n = name.split('.').map(|x| x.parse::<u32>().ok());
    let v = (n.next()??, n.next().unwrap_or(Some(0))?, n.next().unwrap_or(Some(0))?);
    n.next().is_none().then_some(v)
}

fn new_enough(said: &str) -> bool {
    said_version(said).is_some_and(|v| v >= MIN)
}

/// From what `node --version` prints; a warning may stand around it.
fn said_version(out: &str) -> Option<Version> {
    out.lines().filter(|l| l.starts_with('v')).find_map(|l| version_in(l.split('-').next()?))
}

/// The folders `<root>/<version>/<rest>`, newest first, without those that are too old by their name.
fn versions(roots: &[(PathBuf, &str)], prefix: &str) -> Vec<(Version, PathBuf)> {
    let mut all = Vec::new();
    for (root, rest) in roots {
        for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(v) = name.strip_prefix(prefix).and_then(version_in) else { continue };
            // `node@22` does not say which 22 it is.
            if v >= MIN || (v.0 == MIN.0 && !name.contains('.')) {
                all.push((v, e.path().join(rest)));
            }
        }
    }
    all.sort_by_key(|(v, _)| std::cmp::Reverse(*v));
    all
}

/// Where a Node.js of the operator can be: the login shell's PATH and Homebrew, then what version managers keep.
pub(super) fn places(env: &HashMap<String, String>, home: &Path) -> Vec<PathBuf> {
    let path = env.get("PATH").cloned().unwrap_or_default();
    let usual = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    let root = |name: &str, default: &str| env.get(name).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(default));
    const FNM: &str = "installation/bin";
    let mut managed = versions(
        &[
            (root("NVM_DIR", ".nvm").join("versions/node"), "bin"),
            (root("FNM_DIR", ".local/share/fnm").join("node-versions"), FNM),
            (home.join("Library/Application Support/fnm/node-versions"), FNM),
            (home.join(".fnm/node-versions"), FNM),
            // Not Volta's own `bin`: what stands there picks a version by the folder it is started in.
            (root("VOLTA_HOME", ".volta").join("tools/image/node"), "bin"),
            (root("ASDF_DATA_DIR", ".asdf").join("installs/nodejs"), "bin"),
            (root("MISE_DATA_DIR", ".local/share/mise").join("installs/node"), "bin"),
            (root("N_PREFIX", "n").join("n/versions/node"), "bin"),
            ("/usr/local/n/versions/node".into(), "bin"),
        ],
        "",
    );
    managed.extend(versions(&["/opt/homebrew/opt", "/usr/local/opt"].map(|d| (d.into(), "bin")), "node@"));
    managed.sort_by_key(|(v, _)| std::cmp::Reverse(*v));
    std::env::split_paths(&path).chain(usual).chain(managed.into_iter().map(|(_, d)| d)).chain([root("N_PREFIX", "n").join("bin")]).collect()
}

/// The first `node` in `dirs` that runs, is new enough and is `fit`. Each one is run, not just looked at. Limits: for all, for one.
pub(super) fn first(dirs: impl Iterator<Item = PathBuf>, (limit, one): (Duration, Duration), fit: impl Fn(&str) -> bool) -> Option<String> {
    let end = Instant::now() + limit;
    let mut seen = Vec::new();
    for dir in dirs.filter(|d| d.is_absolute()) {
        let node = dir.join("node");
        if seen.contains(&node) || !node.is_file() {
            continue;
        }
        let name = node.to_string_lossy().into_owned();
        seen.push(node);
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let argv = [name.clone(), "--version".into()];
        if fit(&name) && run(&argv, "/", &[], left.min(one), |_| {}).is_ok_and(|(ok, out)| ok && new_enough(&out)) {
            return Some(name);
        }
    }
    None
}

/// Among `places`, else Muya's own copies in `pi`, which have their own time: nothing that hangs can hide them.
pub(super) fn find(places: Vec<PathBuf>, pi: &Path, fit: impl Fn(&str) -> bool) -> Option<Found> {
    if let Some(node) = first(places.into_iter(), (Duration::from_secs(10), Duration::from_secs(5)), &fit) {
        return Some(Found { node, own: None });
    }
    // macOS can look at a program of this size for some seconds before it starts, for example after a system update.
    let own = Duration::from_secs(30);
    versions(&[(pi.into(), "bin")], "node-")
        .into_iter()
        .find_map(|(v, dir)| first(std::iter::once(dir), (own, own), &fit).map(|node| Found { node, own: Some(v) }))
}

/// npm next to this `node`, else in `path`.
pub(super) fn npm_for(node: &str, path: &str) -> Option<PathBuf> {
    let beside = Path::new(node).parent().map(Path::to_path_buf);
    beside.into_iter().chain(std::env::split_paths(path)).map(|d| d.join("npm")).find(|p| p.is_absolute() && p.is_file())
}

/// Starts npm's program with this `node`. Its own first line would take the first `node` of the PATH, which may be too old.
pub(super) fn npm_command(node: &str, npm: &Path) -> Vec<String> {
    match std::fs::canonicalize(npm) {
        Ok(js) if js.extension().is_some_and(|e| e == "js") => vec![node.into(), js.to_string_lossy().into_owned()],
        _ => vec![npm.to_string_lossy().into_owned()],
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Fail {
    /// Nobody answered; the proxy that was asked, without its password.
    Offline(Option<String>),
    Socks,
    Status(u16),
    Redirect,
    TooLarge,
    Broken,
    Slow,
    Hash,
    Archive,
    Unpack(String),
    Signature,
    Start(String),
    Cancelled,
    Disk(String),
}

impl Fail {
    pub fn say(&self) -> String {
        const CHANGED: &str = "Something in this network, such as a proxy or a sign-in page, may have changed it. Try again in another network.";
        let why = match self {
            Fail::Offline(None) => "nodejs.org did not answer. Check the internet connection and try again. If this network needs a proxy, set https_proxy in your login shell and log in to this Mac again.".into(),
            Fail::Offline(Some(p)) => format!("the proxy {p} of your login shell did not lead to nodejs.org. Check it and try again."),
            Fail::Socks => "your login shell sets a SOCKS proxy, which Muya cannot use here. Set https_proxy to an HTTP proxy and log in to this Mac again.".into(),
            Fail::Status(n) => format!("nodejs.org answered with error {n}. Try again later."),
            Fail::Redirect => format!("the answer led to another address, which Muya does not follow. {CHANGED}"),
            Fail::TooLarge => format!("the file is larger than the one Muya expects. {CHANGED}"),
            Fail::Hash => format!("the file is not the one Muya expects, so it was deleted. {CHANGED}"),
            Fail::Broken => "the connection broke off. Try again.".into(),
            Fail::Slow => "it took too long. Try again with a faster connection.".into(),
            Fail::Archive => "the archive holds something it should not, so it was deleted. Update Muya and try again.".into(),
            Fail::Unpack(e) => format!("it could not be unpacked: {e}"),
            Fail::Signature => "it is not signed by the Node.js Foundation, so it was deleted. Update Muya and try again.".into(),
            Fail::Start(e) => format!("it does not start on this Mac: {e}"),
            Fail::Cancelled => "cancelled.".into(),
            Fail::Disk(e) => format!("it could not be saved: {e}"),
        };
        format!("Node.js could not be installed: {why}")
    }
}

fn disk(e: impl std::fmt::Display) -> Fail {
    Fail::Disk(e.to_string())
}

/// The proxy for nodejs.org and the exceptions, by the names that npm knows.
fn proxy_of(env: &HashMap<String, String>) -> (Option<String>, String) {
    let of = |names: &[&str]| names.iter().filter_map(|n| env.get(*n)).map(|v| v.trim().to_string()).find(|v| !v.is_empty());
    (of(&["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY", "http_proxy", "HTTP_PROXY"]), of(&["no_proxy", "NO_PROXY"]).unwrap_or_default())
}

/// What the slow steps ask and tell: whether the operator cancelled, and the process to end then.
pub(super) struct Job<'a> {
    pub stop: &'a dyn Fn() -> bool,
    pub running: &'a dyn Fn(Option<i32>),
}

impl Job<'_> {
    fn run(&self, argv: &[&str], limit: Duration) -> Result<(bool, String), String> {
        let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
        let r = run(&argv, "/", &[("LC_ALL".into(), "C".into())], limit, |p| (self.running)(Some(p)));
        (self.running)(None);
        r
    }
}

/// Downloads, checks and unpacks `r` into `pi`. Its folder gets its name only when all of that is done.
pub(super) fn install(r: &Release, pi: &Path, env: &HashMap<String, String>, job: &Job) -> Result<Found, Fail> {
    let part = pi.join("node.partial");
    let _ = std::fs::remove_dir_all(&part);
    let done = private_dir(&part).map_err(disk).and_then(|()| install_into(&part, r, pi, env, job));
    let _ = std::fs::remove_dir_all(&part);
    done
}

fn install_into(part: &Path, r: &Release, pi: &Path, env: &HashMap<String, String>, job: &Job) -> Result<Found, Fail> {
    let archive = part.join("node.tar.xz");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(disk)?;
    runtime.block_on(async {
        let cancelled = async {
            while !(job.stop)() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        tokio::select! {
            r = tokio::time::timeout(r.limit, fetch(r, env, &archive)) => r.unwrap_or(Err(Fail::Slow)),
            () = cancelled => Err(Fail::Cancelled),
        }
    })?;
    let at = archive.to_string_lossy();
    check_members(&at, part, &r.top(), job)?;
    let out = part.join("out");
    private_dir(&out).map_err(disk)?;
    let (to, skip) = (out.to_string_lossy(), format!("{}/include", r.top()));
    // The headers are 64 MB that only compilers need.
    let argv = ["/usr/bin/tar", "-xf", &at, "-C", &to, "--no-same-owner", "--no-same-permissions", "--exclude", &skip];
    let unpacked = job.run(&argv, Duration::from_secs(300));
    stopped(job)?;
    match unpacked {
        Ok((true, _)) => {}
        Ok((false, why)) => return Err(Fail::Unpack(super::pi_setup::reason(&why))),
        Err(e) => return Err(Fail::Unpack(e)),
    }
    let top = out.join(r.top());
    let node = top.join("bin/node");
    if !(r.signed)(&node) {
        return Err(Fail::Signature);
    }
    // macOS looks at a new program before its first start.
    let (ok, said) = job.run(&[&node.to_string_lossy(), "--version"], Duration::from_secs(60)).map_err(Fail::Start)?;
    stopped(job)?;
    let version = version_in(r.version).unwrap_or_default();
    if !ok || said_version(&said) != Some(version) {
        return Err(Fail::Start(super::pi_setup::reason(&said)));
    }
    private_dir(&top).map_err(disk)?;
    let home = pi.join(format!("node-v{}", r.version));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::rename(&top, &home).map_err(disk)?;
    Ok(Found { node: home.join("bin/node").to_string_lossy().into_owned(), own: Some(version) })
}

fn stopped(job: &Job) -> Result<(), Fail> {
    if (job.stop)() { Err(Fail::Cancelled) } else { Ok(()) }
}

/// Only what is exactly `r.bytes` long and has the pinned hash stays in `to`.
async fn fetch(r: &Release, env: &HashMap<String, String>, to: &Path) -> Result<(), Fail> {
    // The gateway's client crate, so the Mac's own trust store counts.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (proxy, except) = proxy_of(env);
    let mut builder = gateway_http::Client::builder()
        .no_proxy()
        .redirect(gateway_http::redirect::Policy::none())
        .retry(gateway_http::retry::never())
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60));
    let mut asked = None;
    if let Some(p) = proxy.filter(|_| !excluded(&r.url, &except)) {
        if p.to_ascii_lowercase().starts_with("socks") {
            return Err(Fail::Socks);
        }
        // Without what stands before the `@`: a name and a password.
        let shown = p.rsplit('@').next().unwrap_or_default().trim_start_matches("http://").trim_start_matches("https://").trim_end_matches('/').to_string();
        builder = builder.proxy(gateway_http::Proxy::all(&p).map_err(|_| Fail::Offline(Some(shown.clone())))?);
        asked = Some(shown);
    }
    let offline = || Fail::Offline(asked.clone());
    let client = builder.build().map_err(|_| offline())?;
    let mut answer = client.get(&r.url).send().await.map_err(|_| offline())?;
    let status = answer.status();
    if status.is_redirection() {
        return Err(Fail::Redirect);
    }
    if status.as_u16() == 407 {
        return Err(offline());
    }
    if !status.is_success() {
        return Err(Fail::Status(status.as_u16()));
    }
    let mut file = File::options().write(true).create_new(true).open(to).map_err(disk)?;
    let (mut hash, mut got) = (Sha256::new(), 0u64);
    while let Some(chunk) = answer.chunk().await.map_err(|_| Fail::Broken)? {
        got += chunk.len() as u64;
        if got > r.bytes {
            return Err(Fail::TooLarge);
        }
        hash.update(&chunk);
        file.write_all(&chunk).map_err(disk)?;
    }
    if got < r.bytes {
        return Err(Fail::Broken);
    }
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hash == r.sha256 { Ok(()) } else { Err(Fail::Hash) }
}

/// Whether `no_proxy` names the host of `url`: the name, a name above it, or `*`.
fn excluded(url: &str, no_proxy: &str) -> bool {
    let host = gateway_http::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).unwrap_or_default();
    no_proxy.split([',', ' ']).map(|n| n.split(':').next().unwrap_or_default().trim_start_matches("*.").trim_start_matches('.').to_ascii_lowercase()).filter(|n| !n.is_empty())
        .any(|n| n == "*" || host == n || host.ends_with(&format!(".{n}")))
}

/// Refuses the whole archive unless every member is known to stay in `top`. tar has its own checks; these do not depend on them.
fn check_members(archive: &str, part: &Path, top: &str, job: &Job) -> Result<(), Fail> {
    let list = part.join("members");
    let to = File::create(&list).map_err(disk)?;
    let argv = ["/usr/bin/tar", "-tvf", archive, "--numeric-owner"].map(String::from);
    let pid = spawn_cloexec(&argv, Some("/"), &[("LC_ALL".into(), "C".into())], [Stdio::Null, Stdio::Fd(to.as_raw_fd()), Stdio::Null], true).map_err(disk)?;
    (job.running)(Some(pid));
    let code = finish(pid, Duration::from_secs(120));
    (job.running)(None);
    stopped(job)?;
    let text = std::fs::read(&list).map_err(disk)?;
    let text = String::from_utf8(text).map_err(|_| Fail::Archive)?;
    let fine = text.lines().all(|l| harmless(l, top)) && !below_a_link(&text);
    if code == Some(0) && !text.is_empty() && fine { Ok(()) } else { Err(Fail::Archive) }
}

/// Whether a name leads through a link of the archive: it then lies elsewhere than it says, and so does what it links to.
fn below_a_link(list: &str) -> bool {
    let name = |l: &str| l.split_whitespace().nth(8).unwrap_or_default().to_string();
    let links: Vec<String> = list.lines().filter(|l| l.starts_with('l')).map(|l| name(l) + "/").collect();
    list.lines().any(|l| links.iter().any(|k| name(l).starts_with(k)))
}

/// One line of `tar -tvf`: rights, links, owner, group, size, three words of date, name, and for a link `->` and where it leads.
/// A name with a space or an escaped character gives other words and is refused.
fn harmless(line: &str, top: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    let plain = |p: &str| p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._@+-/".contains(&b));
    let (Some(rights), Some(name)) = (words.first(), words.get(8)) else { return false };
    let mut parts = name.strip_suffix('/').unwrap_or(name).split('/');
    let below = parts.next() == Some(top) && parts.all(|p| !["", ".", ".."].contains(&p));
    if !plain(name) || !below || !rights[1..].bytes().all(|b| b"rwx-".contains(&b)) {
        return false;
    }
    match (rights.as_bytes()[0], &words[9..]) {
        (b'-' | b'd', []) => true,
        (b'l', ["->", to]) => {
            let up = to.split('/').take_while(|p| *p == "..").count();
            // `..` further on could follow another link first.
            let on = to.split('/').skip(up).all(|p| !["", ".", ".."].contains(&p));
            plain(to) && on && up < name.split('/').count() - 1
        }
        _ => false,
    }
}

/// Apple's Developer ID of the Node.js Foundation, and the file is as it was signed.
fn by_nodejs(node: &Path) -> bool {
    const WHO: &str = "-R=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
        and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"HX7739G8FX\"";
    let argv = ["/usr/bin/codesign", "--verify", "--strict", WHO, &node.to_string_lossy()].map(String::from);
    run(&argv, "/", &[], Duration::from_secs(60), |_| {}).is_ok_and(|(ok, _)| ok)
}

/// Removes copies other than `keep`, and what a crash left of a download. A copy that a program still runs from stays for the next time.
pub(super) fn tidy(pi: &Path, keep: Option<Version>) {
    let part = pi.join("node.partial");
    let old = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > Duration::from_secs(3600));
    if old(&part) {
        let _ = std::fs::remove_dir_all(&part);
    }
    let Some(keep) = keep else { return };
    for (_, bin) in versions(&[(pi.into(), "bin")], "node-").into_iter().filter(|(v, _)| *v != keep) {
        let Some(dir) = bin.parent().filter(|d| !in_use(d)) else { continue };
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn in_use(dir: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
    let mut all = System::new();
    all.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    all.processes().values().filter_map(|p| p.exe()).any(|e| e.starts_with(&real) || e.starts_with(dir))
}

#[cfg(test)]
#[path = "pi_node_tests.rs"]
mod tests;
