//! The macOS sandbox around the shell commands and the file tools of a Pi agent that works without asking (docs/prd-background-agents.md, rule 6).
//!
//! A command may read the Mac except for secrets, write only in the agent's folder and its own temporary folder, and has no
//! network. Claude does not need this: its automatic mode judges every action itself.

use std::path::{Path, PathBuf};

/// Under the home folder: sign-ins, keys and private data. Never readable.
const SECRETS: [&str; 24] = [
    ".ssh", ".aws", ".gnupg", ".codex", ".pi", ".azure", ".kube", ".docker", ".netrc", ".npmrc", ".pypirc", ".git-credentials", ".password-store",
    ".config/gh", ".config/gcloud", ".config/op", ".config/opencode", ".local/share/opencode",
    "Library/Keychains", "Library/Application Support", "Library/Cookies", "Library/Mail", "Library/Messages", "Library/Containers",
];

fn quote(p: &Path) -> String {
    format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\""))
}

const DATA: &str = "/System/Volumes/Data";

/// `p` with links followed, under the one name that the sandbox uses: macOS also shows every folder below these two.
fn real(p: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let mut at = std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    for alias in ["/.nofollow", DATA] {
        if let Some(short) = at.strip_prefix(alias).ok().map(|rest| Path::new("/").join(rest)) {
            if id(&short).is_some_and(|i| id(&at) == Some(i)) {
                at = short;
            }
        }
    }
    at
}

/// The shared git folder when `cwd` is a linked worktree: committing writes there.
fn shared_git(cwd: &Path) -> Option<PathBuf> {
    let link = std::fs::read_to_string(cwd.join(".git")).ok()?;
    let own = real(&cwd.join(link.strip_prefix("gitdir:")?.trim()));
    // The worktree's own entry must point back here, or any folder could name any git folder.
    let back = std::fs::read_to_string(own.join("gitdir")).ok()?;
    if real(Path::new(back.trim())) != real(&cwd.join(".git")) {
        return None;
    }
    let common = real(&own.join(std::fs::read_to_string(own.join("commondir")).ok()?.trim()));
    own.starts_with(common.join("worktrees")).then_some(common)
}

/// All of them under `home`, as they are named and where links lead: a folder of settings may be kept elsewhere.
fn secrets(home: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = SECRETS.iter().map(|s| home.join(s)).collect();
    for e in std::fs::read_dir(home).into_iter().flatten().flatten() {
        // `.claude`, `.claude.json` and further Claude profiles.
        if e.file_name().to_string_lossy().starts_with(".claude") {
            all.push(e.path());
        }
    }
    let linked: Vec<PathBuf> = all.iter().map(|s| real(s)).filter(|r| !all.contains(r)).collect();
    all.extend(linked);
    all
}

/// True for the home folder, what lies above it and folders like `~/.config`: an agent there could read sign-ins with its file
/// tools and change what starts with the next login.
pub fn holds_secrets(home: &Path, cwd: &Path) -> bool {
    let (home, cwd) = (real(home), real(cwd));
    // What lies above the second name of everything holds it as well.
    secrets(&home).iter().any(|s| s.starts_with(&cwd)) || Path::new(DATA).starts_with(&cwd)
}

/// `cwd` is `own`, lies in it or lies above it. Compared as files, so no other spelling of a name gets past.
pub fn overlaps(own: &Path, cwd: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    let (own, cwd) = (real(own), real(cwd));
    let holds = |above: &Path, below: &Path| id(above).is_some_and(|a| below.ancestors().any(|p| id(p) == Some(a)));
    holds(&own, &cwd) || holds(&cwd, &own) || Path::new(DATA).starts_with(&cwd)
}

/// Where a path leads, also when its end does not exist: links are followed as far as there are any, `..` is taken out.
pub(crate) fn settled(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut todo: Vec<PathBuf> = path.components().rev().map(|c| PathBuf::from(c.as_os_str())).collect();
    let (mut at, mut links) = (PathBuf::new(), 0);
    while let Some(part) = todo.pop() {
        match part.components().next() {
            Some(Component::ParentDir) => { at.pop(); }
            Some(Component::CurDir) | None => {}
            _ => {
                let next = at.join(&part);
                match std::fs::read_link(&next) {
                    Ok(to) if links < 40 => {
                        links += 1;
                        todo.extend(to.components().rev().map(|c| PathBuf::from(c.as_os_str())));
                    }
                    _ => at = next,
                }
            }
        }
    }
    // The existing part as the system spells it.
    let there = at.ancestors().find(|p| p.exists()).unwrap_or(&at).to_path_buf();
    let rest = at.strip_prefix(&there).unwrap_or(Path::new("")).to_path_buf();
    if rest.as_os_str().is_empty() { real(&there) } else { real(&there).join(rest) }
}

/// A proposed read grant must not include a protected folder or any part of one.
pub(crate) fn overlaps_secrets(home: &Path, folder: &Path) -> bool {
    holds_secrets(home, folder) || in_secrets(home, folder)
        || secrets(&real(home)).iter().any(|p| overlaps(p, folder))
}

/// True for a folder inside a secret one: the profile closes it.
pub fn in_secrets(home: &Path, cwd: &Path) -> bool {
    let cwd = real(cwd);
    secrets(&real(home)).iter().any(|s| cwd.starts_with(s))
}

/// Without `write` the folder can only be read. `private` is Muya's Pi folder with the sign-in; `tmp` lies in it and is the only part a command may use.
pub fn profile(home: &Path, cwd: &Path, private: &Path, tmp: &Path, write: bool) -> String {
    let (home, cwd, private, tmp) = (real(home), real(cwd), real(private), real(tmp));
    let mut p = String::from(
        "(version 1)(deny default)(allow process-exec process-fork process-info*)(allow signal (target same-sandbox))\
         (allow sysctl-read)(allow ipc-posix-sem)(allow pseudo-tty)(allow file-ioctl)(allow file-read*)\
         (allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\")(global-name \"com.apple.system.logger\")\
          (global-name \"com.apple.system.notification_center\")(global-name \"com.apple.logd\"))\
         (allow file-write* (literal \"/dev/null\")(literal \"/dev/zero\")(literal \"/dev/tty\")(regex #\"^/dev/(fd/|ttys|ptmx)\"))",
    );
    let mut rule = |verb: &str, ops: &str, kind: &str, at: &Path| p.push_str(&format!("({verb} {ops} ({kind} {}))", quote(at)));
    if write {
        rule("allow", "file-write*", "subpath", &cwd);
    }
    let mut gits = vec![cwd.join(".git")];
    if let Some(g) = shared_git(&cwd).filter(|_| write) {
        rule("allow", "file-write*", "subpath", &g);
        gits.push(g);
    }
    for s in secrets(&home) {
        rule("deny", "file-read* file-write*", "subpath", &s);
    }
    // What git runs later, outside this sandbox, for whoever works here next. A `.git` file could be pointed elsewhere.
    for g in gits {
        for part in ["hooks", "config", "config.worktree"] {
            rule("deny", "file-write*", "subpath", &g.join(part));
        }
        rule("deny", "file-write*", "literal", &g);
    }
    rule("deny", "file-read* file-write*", "subpath", &private);
    rule("allow", "file-read* file-write*", "subpath", &tmp);
    // Last, so no folder the agent was given opens it: where ssh_run and ssh_scp hand over a password.
    rule("deny", "file-read* file-write*", "prefix", &crate::askpass::dir_prefix());
    p
}
