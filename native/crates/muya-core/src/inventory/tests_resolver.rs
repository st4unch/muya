//! Real child processes, injected candidate folders and an injected shell (PRD AC45).

use super::testkit::Fx;
use super::tools::{CliResult, CliRunner, Outcome, ProcessRunner, Resolver, ResolverConfig};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The first start of a new executable can take long on macOS; start it once before the test measures time.
fn warm(path: &Path) {
    let _ = std::process::Command::new(path).env("WARM", "1").stdin(std::process::Stdio::null()).output();
}

fn script(path: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n[ \"$WARM\" = 1 ] && exit 0\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    warm(path);
    path.to_path_buf()
}

fn cfg(fx: &Fx, path_dirs: Vec<PathBuf>, shell: Option<PathBuf>, fixed: Vec<PathBuf>) -> ResolverConfig {
    let mut c = ResolverConfig::with_defaults(fx.home.clone(), path_dirs, shell, fixed);
    c.budget = Duration::from_millis(2400);
    c.step_cut = Duration::from_millis(900);
    c.absent_life = Duration::from_millis(1500);
    c.interactive_pause = Duration::from_millis(1500);
    c
}

/// Roomy limits for the cases that must succeed: a freshly written script can take half a second to start.
fn cfg_roomy(fx: &Fx, path_dirs: Vec<PathBuf>, shell: Option<PathBuf>, fixed: Vec<PathBuf>) -> ResolverConfig {
    let mut c = cfg(fx, path_dirs, shell, fixed);
    c.budget = Duration::from_millis(6000);
    c.step_cut = Duration::from_millis(3000);
    c
}

fn pids_gone(file: &Path, within: Duration) -> bool {
    let pids: Vec<i32> = std::fs::read_to_string(file).unwrap_or_default().split_whitespace().filter_map(|p| p.parse().ok()).collect();
    assert!(!pids.is_empty(), "the scripts recorded no pid");
    let start = Instant::now();
    loop {
        // SAFETY: signal 0 only probes for existence.
        let alive = pids.iter().any(|p| unsafe { libc::kill(*p, 0) } == 0);
        if !alive {
            return true;
        }
        if start.elapsed() > within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn hang(pidfile: &Path) -> String {
    format!("echo $$ >> {p}\nsleep 30 &\necho $! >> {p}\nwait", p = pidfile.display())
}

fn found(r: &Resolver, tool: &str) -> bool {
    matches!(r.resolve(tool).outcome, Outcome::Found(_))
}

#[test]
fn inventory_tool_resolution_bounded() {
    // A shell and a candidate that never exit: timed-out, nothing left running, nothing remembered.
    let fx = Fx::new();
    let pids = fx.base.join("pids");
    let cand_dir = fx.base.join("cand");
    script(&cand_dir.join("codex"), &hang(&pids));
    let shell = script(&fx.base.join("sh-hang"), &hang(&pids));
    let r = Resolver::new(cfg(&fx, vec![cand_dir.clone()], Some(shell.clone()), vec![]));
    let t = Instant::now();
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert!(pids_gone(&pids, Duration::from_secs(1)));
    let spawned = r.spawned.load(Ordering::SeqCst);
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    assert!(r.spawned.load(Ordering::SeqCst) > spawned, "a timeout is not remembered");
    // The candidate is replaced by one that works: found without a Refresh.
    script(&cand_dir.join("codex"), "echo codex-cli 3.1.4");
    let res = r.resolve("codex");
    assert_eq!(res.outcome, Outcome::Found(cand_dir.join("codex")));
    assert_eq!(res.version, "3.1.4");

    // A hanging shell plus a fixed candidate (the Homebrew position) is found within 3 s.
    let fx = Fx::new();
    let pids = fx.base.join("pids");
    let shell = script(&fx.base.join("sh-hang"), &hang(&pids));
    let brew = fx.base.join("brew");
    script(&brew.join("codex"), "echo codex-cli 1.0.0");
    let r = Resolver::new(cfg(&fx, vec![], Some(shell.clone()), vec![brew.clone()]));
    let t = Instant::now();
    assert!(found(&r, "codex"));
    assert!(t.elapsed() < Duration::from_secs(3));
    assert!(pids_gone(&pids, Duration::from_secs(1)));

    // A shell that never exits and nothing else: timed-out, never absent; next call: plain lookup again, no interactive shell.
    let fx = Fx::new();
    let pids = fx.base.join("pids");
    let shell = script(&fx.base.join("sh-hang"), &hang(&pids));
    let r = Resolver::new(cfg(&fx, vec![], Some(shell), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    let (sp, ia) = (r.spawned.load(Ordering::SeqCst), r.interactive.load(Ordering::SeqCst));
    assert_eq!(ia, 1);
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    assert_eq!(r.interactive.load(Ordering::SeqCst), ia, "no interactive shell inside the pause");
    assert_eq!(r.spawned.load(Ordering::SeqCst), sp + 1, "the login-shell lookup starts again");
    assert!(pids_gone(&pids, Duration::from_secs(1)));

    // Plain lookup answers nothing at once, -i never exits.
    let fx = Fx::new();
    let pids = fx.base.join("pids");
    let shell = script(&fx.base.join("sh"), &format!("case \"$*\" in *\" -i \"*) {} ;; *) exit 0 ;; esac", hang(&pids)));
    let r = Resolver::new(cfg(&fx, vec![], Some(shell), vec![]));
    let t = Instant::now();
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(r.interactive.load(Ordering::SeqCst), 1);
    let t = Instant::now();
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    assert!(t.elapsed() < Duration::from_secs(1));
    assert_eq!(r.interactive.load(Ordering::SeqCst), 1);
    std::thread::sleep(Duration::from_millis(1600));
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    assert_eq!(r.interactive.load(Ordering::SeqCst), 2, "started again after the life");
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    r.refresh();
    r.resolve("codex");
    assert_eq!(r.interactive.load(Ordering::SeqCst), 3, "and after a manual Refresh");
    assert!(pids_gone(&pids, Duration::from_secs(1)));
}

#[test]
fn inventory_tool_resolution_bounded_paths() {
    // A script whose interpreter exists only in its own folder; the CLI runner starts it too.
    let fx = Fx::new();
    let dir = fx.base.join("vm");
    script(&dir.join("inv-shim-run"), "shift\ncase \"$1 $2\" in\n\"mcp list\") echo '[{\"name\":\"cx\",\"enabled\":true}]' ;;\n\"plugin list\") echo '{\"installed\":[{\"name\":\"cp\"}]}' ;;\n*) echo codex-cli 0.144.4 ;;\nesac");
    let cand = dir.join("codex");
    std::fs::write(&cand, "#!/usr/bin/env inv-shim-run\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&cand, std::fs::Permissions::from_mode(0o755)).unwrap();
    warm(&cand);
    let r = Resolver::new(cfg_roomy(&fx, vec![dir.clone()], None, vec![]));
    let res = r.resolve("codex");
    assert_eq!(res.outcome, Outcome::Found(cand.clone()));
    assert_eq!(res.version, "0.144.4");
    let runner = ProcessRunner { timeout: Duration::from_secs(4) };
    for (args, want) in [(["mcp", "list", "--json"], "cx"), (["plugin", "list", "--json"], "cp")] {
        match runner.run(&cand, &args, &fx.home) {
            CliResult::Ok(out) => assert!(String::from_utf8_lossy(&out).contains(want)),
            _ => panic!("the call must exit 0 with the folder in front of PATH"),
        }
    }
    // A found path is reused with 0 processes until its mtime changes.
    let n = r.spawned.load(Ordering::SeqCst);
    assert!(found(&r, "codex") && found(&r, "codex"));
    assert_eq!(r.spawned.load(Ordering::SeqCst), n);
    let f = std::fs::OpenOptions::new().write(true).open(&cand).unwrap();
    f.set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
    assert!(found(&r, "codex"));
    assert_eq!(r.spawned.load(Ordering::SeqCst), n + 1);

    // A symlinked candidate: the PATH folder is the lexical parent of the path as found.
    let fx = Fx::new();
    let bin = fx.base.join("bin");
    let target = fx.base.join("target");
    script(&bin.join("inv-shim-run"), "echo codex-cli 2.0.0");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("codex-real"), "#!/usr/bin/env inv-shim-run\n").unwrap();
    std::fs::set_permissions(target.join("codex-real"), std::fs::Permissions::from_mode(0o755)).unwrap();
    warm(&target.join("codex-real"));
    std::os::unix::fs::symlink(target.join("codex-real"), bin.join("codex")).unwrap();
    let r = Resolver::new(cfg_roomy(&fx, vec![bin.clone()], None, vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Found(bin.join("codex")));

    // Absent: no process on following calls until the life passes or a Refresh.
    let fx = Fx::new();
    let r = Resolver::new(cfg(&fx, vec![fx.base.join("none")], Some(script(&fx.base.join("sh-empty"), "exit 1")), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    let n = r.spawned.load(Ordering::SeqCst);
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    assert_eq!(r.spawned.load(Ordering::SeqCst), n);
    r.refresh();
    r.resolve("codex");
    assert!(r.spawned.load(Ordering::SeqCst) > n);
    let n = r.spawned.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1600));
    r.resolve("codex");
    assert!(r.spawned.load(Ordering::SeqCst) > n, "processes start again after the absent life");

    // A tool only the interactive lookup finds; an earlier accepted candidate starts none.
    let fx = Fx::new();
    let elsewhere = fx.base.join("elsewhere");
    script(&elsewhere.join("codex"), "echo codex-cli 5.0.0");
    let shell = script(&fx.base.join("sh-i"), &format!("case \"$*\" in *\" -i \"*) echo noise one; echo noise two; echo noise three; echo {} ;; *) exit 0 ;; esac", elsewhere.join("codex").display()));
    let r = Resolver::new(cfg_roomy(&fx, vec![], Some(shell.clone()), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Found(elsewhere.join("codex")));
    assert_eq!(r.interactive.load(Ordering::SeqCst), 1);
    let early = fx.base.join("early");
    script(&early.join("codex"), "echo codex-cli 1.0.0");
    let r = Resolver::new(cfg_roomy(&fx, vec![early.clone()], Some(shell), vec![]));
    assert!(found(&r, "codex"));
    assert_eq!(r.interactive.load(Ordering::SeqCst), 0);
    // The last line is not an existing file: absent.
    let shell = script(&fx.base.join("sh-bad"), "case \"$*\" in *\" -i \"*) echo /nope/codex ;; *) exit 0 ;; esac");
    let r = Resolver::new(cfg(&fx, vec![], Some(shell), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
}

#[test]
fn inventory_tool_resolution_bounded_hostile() {
    // A grandchild in its own session keeps stdout open after its parent is killed.
    let fx = Fx::new();
    let cand = fx.base.join("cand");
    script(&cand.join("codex"), "perl -MPOSIX -e 'if (fork() == 0) { POSIX::setsid(); exec \"sleep\", \"6\"; }'\nsleep 30");
    let r = Resolver::new(cfg(&fx, vec![cand], None, vec![]));
    let t = Instant::now();
    assert_eq!(r.resolve("codex").outcome, Outcome::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());

    // The interactive shell: stdin from /dev/null, a new session, output capped at 64 KiB.
    let fx = Fx::new();
    let flag = fx.base.join("flag");
    let big = fx.base.join("big");
    let shell = script(&fx.base.join("sh-probe"), &format!(
        "case \"$*\" in *\" -i \"*) if read -r x; then echo open > {f}; else echo eof > {f}; fi\nsid=$(python3 -c 'import os; print(os.getsid(0))')\necho \"$sid $$\" >> {f}\nhead -c 300000 /dev/zero | tr '\\0' 'a'\necho {b} ;; *) exit 0 ;; esac",
        f = flag.display(), b = big.display()));
    // Roomy: on a busy Mac python3 alone can use up the short limit, and the second line is never written.
    let r = Resolver::new(cfg_roomy(&fx, vec![], Some(shell), vec![]));
    let t = Instant::now();
    let out = r.resolve("codex").outcome;
    assert!(t.elapsed() < Duration::from_secs(8) && matches!(out, Outcome::Absent | Outcome::TimedOut), "{out:?}");
    let text = std::fs::read_to_string(&flag).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("eof"));
    let (sid, pid) = lines.next().unwrap().split_once(' ').unwrap();
    assert_eq!(sid, pid, "the interactive shell leads its own session");

    // A candidate that was found but fails (exit 126): no interactive shell while its stat is unchanged.
    let fx = Fx::new();
    let cand = fx.base.join("cand");
    let c = script(&cand.join("codex"), "exit 126");
    let shell = script(&fx.base.join("sh-none"), "exit 0");
    let mut conf = cfg_roomy(&fx, vec![cand.clone()], Some(shell), vec![]);
    conf.absent_life = Duration::ZERO;
    let r = Resolver::new(conf);
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    let first = r.interactive.load(Ordering::SeqCst);
    for _ in 0..3 {
        assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    }
    assert_eq!(r.interactive.load(Ordering::SeqCst), first);
    std::fs::write(&c, "#!/bin/sh\nexit 126\n# changed\n").unwrap();
    let f = std::fs::OpenOptions::new().write(true).open(&c).unwrap();
    f.set_modified(std::time::SystemTime::now() + Duration::from_secs(7)).unwrap();
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent);
    assert_eq!(r.interactive.load(Ordering::SeqCst), first + 1, "one again after its stat changed");

    // The defaults.
    let d = ResolverConfig::with_defaults(fx.home.clone(), vec![], None, vec![]);
    assert_eq!((d.budget, d.step_cut, d.absent_life, d.interactive_pause), (Duration::from_secs(4), Duration::from_secs(2), Duration::from_secs(60), Duration::from_secs(60)));
}

#[test]
fn inventory_tool_resolution_bounded_shell_streams() {
    // The interactive shell's stderr goes to /dev/null, not to a pipe or the parent's stderr.
    let fx = Fx::new();
    let proof = fx.base.join("stderr-proof");
    let elsewhere = fx.base.join("elsewhere");
    script(&elsewhere.join("codex"), "echo codex-cli 1.0.0");
    let shell = script(&fx.base.join("sh-err"), &format!(
        "case \"$*\" in *\" -i \"*) python3 -c 'import os; print(os.path.samestat(os.fstat(2), os.stat(\"/dev/null\")))' > {p}\necho {c} >&2\necho /nope ;; *) exit 0 ;; esac",
        p = proof.display(), c = elsewhere.join("codex").display()));
    let r = Resolver::new(cfg_roomy(&fx, vec![], Some(shell), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Absent, "stderr text must never be read as the answer");
    assert_eq!(std::fs::read_to_string(&proof).unwrap().trim(), "True", "fd 2 is /dev/null");

    // Output past 64 KiB is dropped: the valid path sits inside the cap, a bogus last line beyond it.
    let fx = Fx::new();
    let elsewhere = fx.base.join("elsewhere");
    let tool = script(&elsewhere.join("codex"), "echo codex-cli 1.0.0");
    let shell = script(&fx.base.join("sh-cap"), &format!(
        "case \"$*\" in *\" -i \"*) echo {t}\nhead -c 100000 /dev/zero | tr '\\0' '\\n'\necho /nope/past-cap ;; *) exit 0 ;; esac",
        t = tool.display()));
    let r = Resolver::new(cfg_roomy(&fx, vec![], Some(shell), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Found(tool), "bytes beyond 64 KiB are not kept");

    // Just under the cap the last line is still seen.
    let fx = Fx::new();
    let elsewhere = fx.base.join("elsewhere");
    let tool = script(&elsewhere.join("codex"), "echo codex-cli 1.0.0");
    let shell = script(&fx.base.join("sh-under"), &format!(
        "case \"$*\" in *\" -i \"*) head -c 60000 /dev/zero | tr '\\0' '\\n'\necho {t} ;; *) exit 0 ;; esac",
        t = tool.display()));
    let r = Resolver::new(cfg_roomy(&fx, vec![], Some(shell), vec![]));
    assert_eq!(r.resolve("codex").outcome, Outcome::Found(tool));
}
