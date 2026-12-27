//! Is the agent that runs in a tab older than the one that is installed? (docs/prd-session-refresh.md)
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

type Version = (u64, u64, u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    pub pid: i32,
    pub exe: PathBuf,
    pub argv: Vec<String>,
    /// Seconds since the epoch.
    pub started: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// Empty if not known.
    pub from: String,
    pub to: String,
    /// Only Muya's own server in that session is old, and its tools changed since.
    pub tools_only: bool,
}

fn info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut i: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    (unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut i as *mut libc::proc_bsdinfo).cast(), size) } == size && i.pbi_status != libc::SZOMB).then_some(i)
}

fn exe_of(pid: i32) -> Option<PathBuf> {
    let mut b = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let n = unsafe { libc::proc_pidpath(pid, b.as_mut_ptr().cast(), b.len() as u32) };
    (n > 0).then(|| {
        b.truncate(n as usize);
        OsString::from_vec(b).into()
    })
}

/// What it was started with: the number of arguments, then its path, the arguments and the environment.
fn started_with(pid: i32) -> Option<(usize, Vec<u8>)> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len = 0usize;
    let call = |mib: &mut [i32; 3], buf: *mut libc::c_void, len: &mut usize| unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf, len, std::ptr::null_mut(), 0) };
    if call(&mut mib, std::ptr::null_mut(), &mut len) != 0 {
        return None;
    }
    let mut b = vec![0u8; len];
    if call(&mut mib, b.as_mut_ptr().cast(), &mut len) != 0 || len < 4 {
        return None;
    }
    b.truncate(len);
    let argc = i32::from_ne_bytes(b[..4].try_into().ok()?) as usize;
    b.drain(..4);
    Some((argc, b))
}

/// One variable of its environment. The system does not show the environment of its own programs (/bin/zsh).
pub fn env_of(pid: i32, name: &str) -> Option<String> {
    let (argc, b) = started_with(pid)?;
    let end = b.iter().position(|c| *c == 0)?;
    let first = end + b[end..].iter().position(|c| *c != 0)?;
    b[first..].split(|c| *c == 0).skip(argc).find_map(|v| Some(std::str::from_utf8(v).ok()?.strip_prefix(name)?.strip_prefix('=')?.to_owned()))
}

/// The path it was started with, and its arguments.
fn args_of(pid: i32) -> Option<(PathBuf, Vec<String>)> {
    let (argc, rest) = started_with(pid)?;
    // The path, padding, then the arguments. The environment that follows is not read.
    let end = rest.iter().position(|c| *c == 0)?;
    let first = end + rest[end..].iter().position(|c| *c != 0)?;
    let argv: Vec<String> = rest[first..].split(|c| *c == 0).take(argc).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    (argv.len() == argc).then(|| (OsString::from_vec(rest[..end].to_vec()).into(), argv))
}

pub fn children(pid: i32) -> Vec<i32> {
    let mut b = [0i32; 256];
    let n = unsafe { libc::proc_listchildpids(pid, b.as_mut_ptr().cast(), std::mem::size_of_val(&b) as i32) };
    b[..(n.max(0) as usize).min(b.len())].iter().copied().filter(|p| *p > 0).collect()
}

pub fn proc(pid: i32) -> Option<Proc> {
    let (path, argv) = args_of(pid)?;
    // The system does not name the file of a program that was replaced or removed since, as an update does.
    Some(Proc { pid, exe: exe_of(pid).unwrap_or(path), argv, started: info(pid)?.pbi_start_tvsec as i64 })
}

/// No program holds the terminal of the shell `pid`: it is at its prompt, or about to be.
pub fn shell_is_free(pid: i32) -> bool {
    info(pid).is_some_and(|i| i.e_tpgid == i.pbi_pgid && !children(pid).iter().any(|c| info(*c).is_some_and(|k| k.pbi_pgid == i.pbi_pgid)))
}

/// The process `pid` holds the terminal of the shell `leader`: what is typed there reaches it.
pub fn holds_terminal(leader: i32, pid: i32) -> bool {
    info(leader).zip(info(pid)).is_some_and(|(l, p)| p.pbi_pgid == l.e_tpgid)
}

/// The agent `kind` that holds the terminal of the shell `pid`.
pub fn agent_in(pid: i32, kind: &str) -> Option<Proc> {
    let front = info(pid)?.e_tpgid;
    // A tab without a shell is one program, and what that started is not the program of the tab.
    if let Some(p) = proc(pid).filter(|p| ["claude", "codex", "opencode"].iter().any(|k| is_agent(p, k))) {
        return Some(p).filter(|p| is_agent(p, kind));
    }
    children(pid).into_iter().filter(|c| info(*c).is_some_and(|i| i.pbi_pgid == front)).filter_map(proc).find(|p| is_agent(p, kind))
}

/// `p` is the agent `kind`, by its executable or the name it was started with. A script counts by its own name (Codex from npm runs in
/// node, a shim in a shell); the argument of any other program does not.
pub fn is_agent(p: &Proc, kind: &str) -> bool {
    let base = |s: &str| Path::new(s).file_name().map(|n| n.to_string_lossy().trim_end_matches(".js").to_string()).unwrap_or_default();
    let runs = |s: &str| ["node", "bun", "deno", "sh", "bash", "zsh", "dash"].contains(&base(s).as_str());
    let exe = p.exe.to_string_lossy();
    base(&exe) == kind || p.argv.first().is_some_and(|a| base(a) == kind) || runs(&exe) && p.argv.get(1).is_some_and(|a| base(a) == kind)
}

fn version_in(path: &Path, kind: &str) -> Option<Version> {
    // The folder must come after the program's name: .../claude/versions/2.1.3, not .../node/v22.1.0/lib/.../codex.
    let mut named = false;
    let mut found = None;
    for c in path.components().map(|c| c.as_os_str().to_string_lossy()) {
        if named && found.is_none() {
            found = crate::agents::parse_cli_version(c.split('@').next().unwrap_or_default());
        }
        named |= c.contains(kind);
    }
    found
}

fn text(v: Version) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

fn changed(p: &Path) -> Option<i64> {
    std::fs::metadata(p).ok().map(|m| m.ctime())
}

fn answered(out: &str) -> Option<Version> {
    out.split_whitespace().find_map(|w| crate::agents::parse_cli_version(w.trim_start_matches('v')))
}

/// What `program --version` says; asked again only when the file changed.
fn installed(program: &Path) -> Option<Version> {
    static KNOWN: Mutex<Vec<(PathBuf, i64, Option<Version>)>> = Mutex::new(Vec::new());
    let at = changed(program)?;
    if let Some(k) = KNOWN.lock().ok()?.iter().find(|k| k.0 == program && k.1 == at) {
        return k.2;
    }
    let mut c = std::process::Command::new(program);
    if let Some(d) = program.parent() {
        // npm installs a Node launcher; node is next to it.
        let path = std::env::var_os("PATH").unwrap_or_default();
        c.env("PATH", std::env::join_paths(std::iter::once(d.to_path_buf()).chain(std::env::split_paths(&path))).ok()?);
    }
    let out = crate::opencode::output_capped(c.arg("--version"), crate::opencode::CLI_TIMEOUT).ok()?;
    let v = answered(&String::from_utf8_lossy(&out.stdout));
    let mut known = KNOWN.lock().ok()?;
    known.retain(|k| k.0 != program);
    known.push((program.to_path_buf(), at, v));
    v
}

/// `p` is Muya's own tool server, and began before the tools it would have now: the date of the file, which an update with the same
/// tools keeps (`app_location::install_copy`).
fn old_server(p: &Proc) -> bool {
    p.exe.file_name().is_some_and(|n| n == crate::app_location::MCP_BIN_NAME) && std::fs::metadata(&p.exe).is_ok_and(|m| m.mtime() > p.started)
}

/// `program`: the installation Muya would start now. An installation whose layout is not understood gives `None`.
pub fn update(kind: &str, p: &Proc, program: &Path) -> Option<Update> {
    let to = installed(program)?;
    let real = std::fs::canonicalize(program).ok()?;
    let paths: Vec<PathBuf> = std::iter::once(p.exe.clone()).chain(p.argv.iter().take(2).map(PathBuf::from).filter(|a| a.is_absolute())).collect();
    if let Some(from) = paths.iter().find_map(|f| version_in(f, kind)).filter(|_| version_in(&real, kind) == Some(to)) {
        if from < to {
            return Some(Update { from: text(from), to: text(to), tools_only: false });
        }
    } else {
        // Replaced in place (npm): the running one is of that installation and began before the files came.
        let dir = real.parent()?;
        let root = if dir.ends_with("bin") { dir.parent()? } else { dir };
        let here = root.components().count() > 2 && paths.iter().any(|f| f.starts_with(root) || f.canonicalize().is_ok_and(|f| f.starts_with(root)));
        if here && changed(&real).is_some_and(|t| t > p.started) {
            return Some(Update { from: String::new(), to: text(to), tools_only: false });
        }
    }
    children(p.pid).into_iter().filter_map(proc).any(|c| old_server(&c)).then(|| Update { from: String::new(), to: text(to), tools_only: true })
}

/// The options of a running agent that its next start gets too, and the names of those it does not. Permissions, the conversation and the
/// prompt are not among either: the caller sets the first two, and a prompt must never be sent twice.
pub fn kept_options(kind: &str, argv: &[String]) -> (Vec<String>, Vec<String>) {
    // (names, values: 0 none, 1 one, 2 up to the next option), kept or dropped without a word.
    type Rule = (&'static [&'static str], u8);
    let (keep, drop): (&[Rule], &[Rule]) = match kind {
        "claude" => (
            &[
                (&["--model", "--settings", "--setting-sources", "--effort", "--agent", "--agents", "--append-system-prompt", "--append-system-prompt-file", "--fallback-model", "--plugin-dir", "--name", "-n"], 1),
                (&["--mcp-config", "--add-dir", "--allowedTools", "--allowed-tools", "--disallowedTools", "--disallowed-tools", "--tools", "--channels", "--dangerously-load-development-channels", "--betas"], 2),
                (&["--strict-mcp-config", "--verbose", "--ide", "--chrome", "--no-chrome"], 0),
            ],
            &[(&["--resume", "-r", "--session-id", "--permission-mode"], 1), (&["--continue", "-c", "--fork-session", "--dangerously-skip-permissions", "--allow-dangerously-skip-permissions"], 0)],
        ),
        "codex" => (
            &[(&["--model", "-m", "--config", "-c", "--profile", "-p", "--add-dir", "--enable", "--disable"], 1), (&["--search", "--no-alt-screen"], 0)],
            &[(&["--sandbox", "-s", "--ask-for-approval", "-a"], 1), (&["--no-daemon", "--last", "--full-auto", "--dangerously-bypass-approvals-and-sandbox"], 0)],
        ),
        _ => (&[], &[(&["--session", "-s", "--prompt", "--agent"], 1), (&["--standalone", "--auto", "--continue", "-c"], 0)]),
    };
    let find = |rules: &[Rule], n: &str| rules.iter().find(|r| r.0.contains(&n)).map(|r| r.1);
    let (mut kept, mut lost) = (vec![], vec![]);
    let mut it = argv.iter().skip(1).peekable();
    while let Some(a) = it.next() {
        if a == "--" {
            break;
        }
        if !a.starts_with('-') || a == "-" {
            continue;
        }
        let (name, joined) = a.split_once('=').map_or((a.as_str(), false), |(n, _)| (n, true));
        let (stays, values) = match (find(keep, name), find(drop, name)) {
            (Some(v), _) => (true, v),
            (_, Some(v)) => (false, v),
            _ => {
                lost.push(name.to_string());
                (false, 0)
            }
        };
        let mut words = vec![a.clone()];
        while !joined && it.peek().is_some_and(|n| (values == 1 && words.len() == 1) || (values == 2 && !n.starts_with('-'))) {
            words.push(it.next().unwrap().clone());
        }
        if stays {
            kept.extend(words);
        }
    }
    lost.dedup();
    (kept, lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_of_every_agent_is_understood() {
        for (says, is) in [("2.1.358 (Claude Code)", (2, 1, 358)), ("codex-cli 0.179.0", (0, 179, 0)), ("opencode v2.5.1", (2, 5, 1))] {
            assert_eq!(answered(says), Some(is), "{says}");
        }
        assert_eq!(answered("no idea"), None);
    }

    #[test]
    fn a_running_program_is_known_after_its_file_was_replaced_or_removed() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().canonicalize().unwrap().join("agent");
        std::fs::copy("/bin/sleep", &p).unwrap();
        let mut c = std::process::Command::new(&p).arg("30").spawn().unwrap();
        let pid = c.id() as i32;
        let exe = |what: &str| assert_eq!(proc(pid).map(|x| (x.exe, x.argv.len())), Some((p.clone(), 2)), "{what}");
        // The system checks a new program before it lets it start.
        (0..100).take_while(|_| proc(pid).is_none_or(|x| x.exe != p)).for_each(|_| std::thread::sleep(std::time::Duration::from_millis(50)));
        exe("as started");
        std::fs::copy("/bin/sleep", d.path().join("new")).unwrap();
        std::fs::rename(d.path().join("new"), &p).unwrap();
        exe("replaced");
        std::fs::remove_file(&p).unwrap();
        exe("removed");
        c.kill().unwrap();
        c.wait().unwrap();
    }

    #[test]
    fn an_agent_is_known_by_its_own_name_and_not_by_an_argument() {
        let is = |exe: &str, argv: &[&str], kind: &str| is_agent(&Proc { pid: 1, exe: exe.into(), argv: argv.iter().map(|a| a.to_string()).collect(), started: 0 }, kind);
        assert!(is("/x/share/claude/versions/2.1.358", &["claude", "--resume", "a"], "claude"), "installed by its own installer");
        assert!(is("/x/bin/node", &["node", "/x/bin/codex", "resume"], "codex") && is("/x/bin/node", &["node", "/x/codex/bin/codex.js"], "codex"), "from npm");
        assert!(is("/bin/sh", &["/bin/sh", "/x/bin/claude"], "claude"), "a shim");
        assert!(is("/x/opencode", &["opencode"], "opencode"));
        assert!(!is("/usr/bin/vim", &["vim", "claude"], "claude") && !is("/usr/bin/less", &["less", "/x/codex"], "codex"));
        assert!(!is("/x/bin/node", &["node", "server.js", "codex"], "codex") && !is("/x/codex", &["codex", "claude"], "claude"));
    }

    use std::os::unix::fs::{symlink, PermissionsExt};

    fn program(p: &Path, version: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn running(exe: &Path, started: i64) -> Proc {
        Proc { pid: 0, exe: exe.into(), argv: vec!["x".into()], started }
    }

    #[test]
    fn an_older_program_is_found_by_its_folder_or_by_its_age() {
        let d = tempfile::tempdir().unwrap();
        let d = d.path().canonicalize().unwrap();
        let now = changed(&d).unwrap();
        // Claude: one folder per version and a link to the current one.
        let new = d.join("share/claude/versions/bundles/2.1.358@ab.cd/claude.app/claude");
        program(&new, "2.1.358 (Claude Code)");
        let link = d.join("bin/claude");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&new, &link).unwrap();
        let old = d.join("share/claude/versions/2.1.9");
        assert_eq!(update("claude", &running(&old, now), &link), Some(Update { from: "2.1.9".into(), to: "2.1.358".into(), tools_only: false }));
        assert_eq!(update("claude", &running(&new, now - 100), &link), None);
        assert_eq!(update("claude", &running(&d.join("share/claude/versions/2.2.0"), now), &link), None, "a newer one stays");
        // npm: the same place, under a folder of another version.
        let js = d.join("node/v22.1.0/lib/codex/bin/codex.js");
        program(&js, "codex-cli 0.180.0");
        let native = d.join("node/v22.1.0/lib/codex/vendor/codex");
        assert_eq!(update("codex", &running(&native, now - 100), &js), Some(Update { from: String::new(), to: "0.180.0".into(), tools_only: false }));
        assert_eq!(update("codex", &running(&native, now + 100), &js), None, "started after the update");
        assert_eq!(update("codex", &running(&d.join("else/codex"), now - 100), &js), None, "another installation");
        assert_eq!(update("codex", &running(&native, 0), &d.join("gone")), None);
    }

    #[test]
    fn a_tool_server_is_old_by_the_date_of_its_file_and_not_by_when_that_was_put_there() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(crate::app_location::MCP_BIN_NAME);
        program(&f, "x");
        let now = changed(&f).unwrap();
        assert!(old_server(&running(&f, now - 100)));
        assert!(!old_server(&running(&f, now + 100)));
        // Put there now with the date of the one before: the same tools.
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(5000)).unwrap();
        assert!(!old_server(&running(&f, now - 100)));
        assert!(!old_server(&running(&d.path().join("other"), now - 100)));
    }

    #[test]
    fn a_restart_keeps_known_options_and_never_the_prompt() {
        let v = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let (kept, lost) = kept_options("claude", &v("claude --model opus --resume id --settings {} --permission-mode plan --dangerously-load-development-channels server:a server:b --new-thing=1 -- do --model it"));
        assert_eq!(kept, v("--model opus --settings {} --dangerously-load-development-channels server:a server:b"));
        assert_eq!(lost, ["--new-thing"]);
        assert_eq!(kept_options("claude", &v("claude --dangerously-skip-permissions prompt")), (vec![], vec![]));
        assert_eq!(kept_options("codex", &v("codex resume --no-daemon -c a=1 --sandbox read-only id")), (v("-c a=1"), vec![]));
        assert_eq!(kept_options("opencode", &v("opencode --standalone --prompt --odd --auto")), (vec![], vec![]));
    }

    #[test]
    fn the_program_of_a_process_is_read() {
        let mut c = std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let p = proc(c.id() as i32).unwrap();
        assert_eq!((p.exe.to_str(), p.argv.as_slice()), (Some("/bin/sleep"), ["/bin/sleep".to_string(), "5".into()].as_slice()));
        assert!(children(std::process::id() as i32).contains(&p.pid));
        let _ = c.kill();
        let _ = c.wait();
        assert_eq!(proc(p.pid), None);
    }
}
