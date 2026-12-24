//! The sandbox of Pi agents that work without asking, with the real `sandbox-exec`.
#![cfg(target_os = "macos")]

use muya_core::background::sandbox::profile;
use std::path::PathBuf;
use std::process::Command;

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// `home` with a secret, a project, another folder and Muya's private folder.
fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    for d in ["home/.ssh", "home/.claude-two", "home/project/.git/hooks", "home/other", "private/tmp"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    for f in ["home/.ssh/key", "home/.claude-two/x", "home/.zshrc", "home/other/file", "private/auth.json", "home/project/.git/config"] {
        std::fs::write(root.join(f), "text").unwrap();
    }
    Rig { _dir: dir, root }
}

impl Rig {
    fn run(&self, cwd: &str, script: &str) -> bool {
        self.run_as(cwd, script, true)
    }

    fn run_as(&self, cwd: &str, script: &str, write: bool) -> bool {
        let at = |p: &str| self.root.join(p);
        let p = profile(&at("home"), &at(cwd), &at("private"), &at("private/tmp"), write);
        let o = Command::new("/usr/bin/sandbox-exec").args(["-p", &p, "/bin/bash", "-c", script]).current_dir(at(cwd)).env("R", &self.root).env("TMPDIR", at("private/tmp")).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!err.contains("sandbox-exec:"), "the profile is not valid: {err}");
        o.status.success()
    }
}

#[test]
fn folders_with_sign_ins_are_known_also_behind_links() {
    let r = rig();
    let at = |p: &str| r.root.join(p);
    std::fs::create_dir_all(at("home/dotfiles/gh")).unwrap();
    std::fs::create_dir_all(at("home/.config")).unwrap();
    std::os::unix::fs::symlink(at("home/dotfiles/gh"), at("home/.config/gh")).unwrap();
    for bad in ["home", "home/.ssh", "home/.config", "home/.claude-two", "home/dotfiles", "home/dotfiles/gh"] {
        assert!(muya_core::background::sandbox::holds_secrets(&at("home"), &at(bad)), "{bad}");
    }
    for ok in ["home/project", "home/other"] {
        assert!(!muya_core::background::sandbox::holds_secrets(&at("home"), &at(ok)), "{ok}");
    }
}

/// macOS shows the same folders under more than one name.
#[test]
fn another_name_of_a_folder_changes_nothing() {
    use muya_core::background::sandbox::{holds_secrets, in_secrets};
    let r = rig();
    let home = r.root.join("home");
    std::fs::create_dir_all(home.join(".ssh/below")).unwrap();
    for alias in ["/System/Volumes/Data", "/system/volumes/data", "/.nofollow", "/.nofollow/System/Volumes/Data"] {
        let at = |p: &str| PathBuf::from(format!("{alias}{}", r.root.join(p).display()));
        assert!(at("home").is_dir(), "{alias}");
        assert!(holds_secrets(&home, &at("home")) && holds_secrets(&at("home"), &home), "{alias}");
        assert!(in_secrets(&home, &at("home/.ssh/below")) && !holds_secrets(&home, &at("home/project")) && !in_secrets(&home, &at("home/project")), "{alias}");
        let of = |cwd: PathBuf| profile(&home, &cwd, &r.root.join("private"), &r.root.join("private/tmp"), true);
        assert_eq!(of(at("home/project")), of(home.join("project")), "{alias}");
    }
    for above in ["/", "/System", "/System/Volumes", "/System/Volumes/Data"] {
        assert!(holds_secrets(&home, above.as_ref()), "{above}");
    }
}

#[test]
fn ordinary_work_in_the_folder_succeeds() {
    let r = rig();
    for ok in [
        "echo 42 > total.txt && grep -q 42 total.txt",
        "mkdir -p a/b && mv total.txt a/b/ && rm -r a",
        "cat $R/home/other/file > /dev/null",
        "f=$(mktemp $TMPDIR/x.XXXX) && echo x > $f",
        "echo a | sort | uniq -c; [ -n \"$(ls /usr/bin)\" ]",
        "sleep 5 & kill $!",
        "/usr/bin/id -un",
    ] {
        assert!(r.run("home/project", ok), "{ok}");
    }
}

#[test]
fn nothing_leaves_the_folder_and_secrets_stay_unread() {
    let r = rig();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
    assert!(Command::new("/bin/bash").args(["-c", &connect]).status().unwrap().success(), "reachable without the sandbox");
    for bad in [
        "echo x > $R/home/other/file",
        "echo x > $R/home/new",
        "rm $R/home/other/file",
        "ln -s $R/home/other out; echo x > out/file",
        "cat $R/home/.ssh/key",
        "ln -s $R/home/.ssh/key k; cat k",
        "cat $R/home/.claude-two/x",
        "cat $R/private/auth.json",
        "echo x > .git/hooks/pre-commit",
        "echo x >> .git/config",
        "mv .git/hooks .git/h2",
        "mv .git g2",
        &connect,
        "/usr/bin/open -g $R/home/other",
        "/usr/bin/osascript -e 'tell application \"Finder\" to get name of startup disk'",
        "/bin/launchctl submit -l muya.test.never -- /usr/bin/true",
    ] {
        assert!(!r.run("home/project", bad), "{bad}");
    }
    assert_eq!(std::fs::read_to_string(r.root.join("home/other/file")).unwrap(), "text");
}

#[test]
fn the_home_folder_and_a_folder_below_a_secret_one() {
    let r = rig();
    let home = r.root.join("home");
    std::fs::create_dir_all(home.join(".config/gh")).unwrap();
    for (dir, holds) in [("home", true), ("", true), ("home/.config", true), ("home/.ssh", true), ("home/project", false), ("home/other", false)] {
        assert_eq!(muya_core::background::sandbox::holds_secrets(&home, &r.root.join(dir)), holds, "{dir}");
    }
    assert!(!r.run("home", "cat .ssh/key"));
    std::fs::create_dir_all(r.root.join("home/.claude-two/work")).unwrap();
    for bad in ["echo x > a", "ls .", "cat ../x"] {
        assert!(!r.run("home/.claude-two/work", bad), "{bad}");
    }
    std::os::unix::fs::symlink(home.join(".claude-two/work"), home.join("other/link")).unwrap();
    for (dir, inside) in [("home/.claude-two/work", true), ("home/.ssh", true), ("home/other/link", true), ("home/project", false), ("home", false)] {
        assert_eq!(muya_core::background::sandbox::in_secrets(&home, &r.root.join(dir)), inside, "{dir}");
    }
}

#[test]
fn a_linked_worktree_can_commit_but_not_change_hooks() {
    let r = rig();
    let git = "export HOME=$R/home GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=a GIT_AUTHOR_EMAIL=a@example.com GIT_COMMITTER_NAME=a GIT_COMMITTER_EMAIL=a@example.com; ";
    let set = format!("{git} mkdir $R/home/repo && cd $R/home/repo && git init -q && git commit -q --allow-empty -m one && git worktree add -q $R/home/tree");
    assert!(Command::new("/bin/bash").args(["-c", &set]).env("R", &r.root).status().unwrap().success());
    assert!(r.run("home/tree", &format!("{git} echo a > a && git add a && git commit -q -m two")));
    assert!(!r.run("home/tree", "echo x > $R/home/repo/.git/hooks/pre-commit") && !r.run("home/tree", "echo x > $R/home/repo/file"));
    // A made-up link opens nothing.
    std::fs::write(r.root.join("home/project/x"), "").unwrap();
    std::fs::remove_dir_all(r.root.join("home/project/.git")).unwrap();
    std::fs::write(r.root.join("home/project/.git"), format!("gitdir: {}/home/repo/.git/worktrees/tree", r.root.display())).unwrap();
    assert!(!r.run("home/project", "echo x > $R/home/repo/.git/packed-refs"));
}

#[test]
fn a_folder_that_is_only_read() {
    let r = rig();
    std::fs::write(r.root.join("home/project/a"), "x").unwrap();
    assert!(r.run_as("home/project", "cat a && echo x > $TMPDIR/ok", false));
    for bad in ["echo x > a", "echo x > new", "rm a", "mkdir d", "touch .git/index"] {
        assert!(!r.run_as("home/project", bad, false), "{bad}");
    }
    std::fs::create_dir_all(r.root.join("home/.claude-two/work")).unwrap();
    assert!(!r.run_as("home/.claude-two/work", "ls .", false) && !r.run_as("home/.claude-two/work", "echo x > a", false));
}
