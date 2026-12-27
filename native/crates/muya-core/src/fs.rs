//! Scoped filesystem reads for the workspace file tree. Custom commands over
//! `std::fs` (not the fs plugin) so we own the security check: directory listing is
//! only ever lazy and read-only. The frontend feeds these from user-picked workspace
//! roots.

use std::path::Path;
use std::process::Command;

use crate::app_location::{bundle_root_from_exe, path_is_translocated};

use serde::Serialize;

/// A single directory entry for the file tree.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
}

/// List the immediate children of a directory. Directories first, then files, each
/// alphabetical. Hidden entries (dotfiles) and heavy build dirs are included but the
/// frontend may choose to fold them. Errors (missing dir, permission) return Err.
pub fn list_dir(path: String) -> Result<Vec<DirEntry>, String> {
    let p = Path::new(&path);
    // `Path::is_dir()` swallows the error and answers `false`, so a folder the
    // operator is merely BLOCKED from used to be reported as "not a directory" —
    // the one diagnosis guaranteed to send them looking in the wrong place.
    // Ask for the metadata directly so EPERM stays distinguishable from ENOENT.
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(format!("not a directory: {path}")),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(access_denied_message(&path))
        }
        Err(e) => return Err(format!("cannot read {path}: {e}")),
    }
    let mut entries: Vec<DirEntry> = std::fs::read_dir(p)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                access_denied_message(&path)
            } else {
                format!("read_dir failed: {e}")
            }
        })?
        .filter_map(|res| res.ok())
        .map(|e| {
            let is_directory = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            DirEntry {
                name: e.file_name().to_string_lossy().into_owned(),
                path: e.path().to_string_lossy().into_owned(),
                is_directory,
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_directory
            .cmp(&a.is_directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// Read a UTF-8 text file for the editor. Rejects very large files to keep the
/// editor responsive.
pub fn read_file(path: String) -> Result<String, String> {
    let p = Path::new(&path);
    let meta = std::fs::metadata(p).map_err(|e| format!("stat failed: {e}"))?;
    if meta.len() > 5_000_000 {
        return Err("file too large (>5MB) to open in the editor".into());
    }
    std::fs::read_to_string(p).map_err(|e| format!("read failed: {e}"))
}

/// Largest file `read_file_bytes` hands to the viewer (images, PDFs). The webview holds
/// a copy or two of it (Blob / pdf.js), so this bounds a viewer's memory.
const MAX_VIEW_BYTES: u64 = 100 * 1024 * 1024;

/// Raw bytes of a file for the image/PDF viewers. Returned as a binary IPC response
/// (an ArrayBuffer in JS — no JSON number array, no base64), so the webview renders
/// from memory instead of the asset protocol, whose path scope silently refused
/// files under dot-folders. Regular files only, capped at MAX_VIEW_BYTES.

fn read_view_bytes(p: &Path, max: u64) -> Result<Vec<u8>, String> {
    let denied = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            access_denied_message(&p.to_string_lossy())
        } else {
            format!("cannot open {}: {e}", p.display())
        }
    };
    let meta = std::fs::metadata(p).map_err(denied)?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", p.display()));
    }
    if meta.len() > max {
        return Err(format!(
            "{} is too large to preview ({} MB, limit {} MB)",
            p.display(),
            meta.len() / 1_048_576,
            max / 1_048_576
        ));
    }
    // Read through a cap, not `fs::read`: the file can grow after the size check.
    use std::io::Read;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(p)
        .and_then(|f| f.take(max + 1).read_to_end(&mut buf))
        .map_err(denied)?;
    if buf.len() as u64 > max {
        return Err(format!(
            "{} grew past the {} MB preview limit while reading",
            p.display(),
            max / 1_048_576
        ));
    }
    Ok(buf)
}

/// Write text back to a file (editor save).
pub fn write_file(path: String, content: String) -> Result<(), String> {
    let path = crate::validate::valid_mutable_path(&path)?;
    std::fs::write(Path::new(&path), content).map_err(|e| format!("write failed: {e}"))
}

/// Create a new, empty file (File > New File). Never truncates: if the path already
/// exists it's left untouched (the caller just opens it). Parent dirs are created.
pub fn create_file(path: String) -> Result<(), String> {
    let path = crate::validate::valid_mutable_path(&path)?;
    let p = Path::new(&path);
    if p.exists() {
        return Ok(()); // open the existing file rather than overwrite it
    }
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    std::fs::write(p, "").map_err(|e| format!("create failed: {e}"))
}

/// Classify a dropped path so the frontend can route it: a directory becomes a
/// workspace root, a file opens in the editor. Returns "dir", "file", or "missing".
pub fn path_kind(path: String) -> String {
    match std::fs::metadata(Path::new(&path)) {
        Ok(m) if m.is_dir() => "dir".into(),
        Ok(_) => "file".into(),
        Err(_) => "missing".into(),
    }
}

/// Create a new directory (File tree > New Folder). Idempotent: an existing dir is
/// left untouched. Parent dirs are created as needed.
pub fn create_dir(path: String) -> Result<(), String> {
    let path = crate::validate::valid_mutable_path(&path)?;
    std::fs::create_dir_all(Path::new(&path)).map_err(|e| format!("mkdir failed: {e}"))
}

/// Read a file's committed (HEAD) version for diffing against the working tree.
/// Returns the HEAD content, or an empty string if the file is untracked/new (so the
/// diff shows it as fully added). Errors only if the path isn't inside a git repo.
pub fn read_head_file(path: String) -> Result<String, String> {
    // Canonicalize so it matches git's (also-canonical) toplevel even when the path
    // contains symlinks (e.g. macOS /var → /private/var).
    let canon = Path::new(&path).canonicalize().ok();
    let p = canon.as_deref().unwrap_or_else(|| Path::new(&path));
    let dir = p.parent().ok_or("invalid path")?;
    let root_out = Command::new("git")
        .args(["-C"])
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| format!("git not found: {e}"))?;
    if !root_out.status.success() {
        return Err("not inside a git repository".into());
    }
    let root = String::from_utf8_lossy(&root_out.stdout).trim().to_string();
    let rel = p
        .strip_prefix(&root)
        .map(|r| r.to_string_lossy().into_owned())
        .map_err(|_| "file outside repo root".to_string())?;
    let show = Command::new("git")
        .args(["-C", &root, "show", &format!("HEAD:{rel}")])
        .output()
        .map_err(|e| format!("git show failed: {e}"))?;
    if !show.status.success() {
        // Untracked / new file → no HEAD version; diff against empty.
        return Ok(String::new());
    }
    Ok(String::from_utf8_lossy(&show.stdout).into_owned())
}

/// Create an isolated git worktree for a new agent branch and copy gitignored env
/// files into it. Returns the worktree path. Requires `repo` to be inside a git repo.
pub fn create_worktree(repo: String, branch: String) -> Result<String, String> {
    let branch = crate::validate::valid_branch(&branch)?;
    let branch = branch.as_str();
    let root_out = Command::new("git")
        .args(["-C", &repo, "rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| format!("git not found: {e}"))?;
    if !root_out.status.success() {
        return Err("workspace is not a git repository".into());
    }
    let root = String::from_utf8_lossy(&root_out.stdout).trim().to_string();
    let root_path = Path::new(&root);
    let repo_name = root_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let safe_branch = branch.replace('/', "-");
    let wt = root_path
        .parent()
        .ok_or("repo has no parent dir")?
        .join(format!("{repo_name}-worktrees"))
        .join(&safe_branch);
    let wt_str = wt.to_string_lossy().into_owned();

    // Try creating a new branch; if it already exists, attach to it without -b.
    let add = Command::new("git")
        .args(["-C", &root, "worktree", "add", "-b", branch, &wt_str])
        .output()
        .map_err(|e| format!("git worktree add failed: {e}"))?;
    if !add.status.success() {
        let retry = Command::new("git")
            .args(["-C", &root, "worktree", "add", &wt_str, branch])
            .output()
            .map_err(|e| format!("git worktree add failed: {e}"))?;
        if !retry.status.success() {
            // When the first try failed because the branch exists, the second one says why it cannot be used either
            // ("already checked out at …"); otherwise the first message is the useful one.
            let first = String::from_utf8_lossy(&add.stderr);
            let why = if first.contains("already exists") { String::from_utf8_lossy(&retry.stderr) } else { first };
            return Err(format!("git worktree add failed: {}", why.trim().trim_start_matches("fatal: ")));
        }
    }

    // Copy gitignored env files the new worktree won't get from git.
    for f in [".env", ".env.local"] {
        let src = root_path.join(f);
        if src.exists() {
            let _ = std::fs::copy(&src, wt.join(f));
        }
    }
    Ok(wt_str)
}

/// A git branch mapped onto the frontend `GitBranchState` contract.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchState {
    pub name: String,
    /// PRD (main/release) | WIP (feature/fix) | OPEN (everything else)
    #[serde(rename = "type")]
    pub kind: String,
    pub last_commit: String,
    pub author: String,
    /// synced | ahead | diverged
    pub status: String,
    /// Branch this most likely forked from (closest divergence); None for the root.
    pub parent: Option<String>,
}

/// `has_worktree`: true when a `git worktree` (linked or primary) currently has this
/// branch checked out — the real signal that someone (a person or an agent) is
/// actively working on it, regardless of naming convention. Falls back to common
/// prefix conventions for branches without a worktree the app happens to know about,
/// so a bare-checkout `feature/x` still classifies sensibly.
fn branch_kind(name: &str, has_worktree: bool) -> &'static str {
    if name == "main" || name == "master" || name.starts_with("release/") {
        "PRD"
    } else if has_worktree
        || name.starts_with("feature/")
        || name.starts_with("feat/")
        || name.starts_with("fix/")
        || name.starts_with("bugfix/")
        || name.starts_with("hotfix/")
        || name.starts_with("wip/")
        || name.starts_with("chore/")
    {
        "WIP"
    } else {
        "OPEN"
    }
}

/// Branches currently checked out in any worktree of `repo` (primary + linked).
/// Best-effort: an empty set on any git failure just means nothing gets the
/// worktree-based WIP bump, falling back to prefix-only classification.
fn worktree_branches(repo: &str) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    let out = match Command::new("git")
        .args(["-C", repo, "worktree", "list", "--porcelain"])
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return set,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("branch ") {
            let name = rest.strip_prefix("refs/heads/").unwrap_or(rest);
            set.insert(name.to_string());
        }
    }
    set
}

fn track_to_status(track: &str) -> &'static str {
    let ahead = track.contains("ahead");
    let behind = track.contains("behind");
    if ahead && behind {
        "diverged"
    } else if ahead {
        "ahead"
    } else {
        "synced"
    }
}

/// List local branches of a repo for the topology view. Returns empty if not a git
/// repo (UI just shows nothing rather than erroring).
pub async fn list_branches(repo: String) -> Result<Vec<GitBranchState>, String> {
    // `git for-each-ref` subprocess — run on the blocking pool so this (polled)
    // command never occupies a tokio worker thread (L31).
    tokio::task::spawn_blocking(move || list_branches_sync(repo))
        .await
        .map_err(|e| format!("list_branches join: {e}"))?
}

fn list_branches_sync(repo: String) -> Result<Vec<GitBranchState>, String> {
    let fmt = "%(refname:short)\x1f%(upstream:track)\x1f%(authorname)\x1f%(subject)";
    let out = Command::new("git")
        .args(["-C", &repo, "for-each-ref", "--format", fmt, "refs/heads/"])
        .output()
        .map_err(|e| format!("git not found: {e}"))?;
    if !out.status.success() {
        return Ok(vec![]); // not a git repo
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let wt_branches = worktree_branches(&repo);
    let mut branches = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let parts: Vec<&str> = line.split('\x1f').collect();
        let name = parts.first().copied().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let track = parts.get(1).copied().unwrap_or("");
        branches.push(GitBranchState {
            kind: branch_kind(&name, wt_branches.contains(&name)).to_string(),
            status: track_to_status(track).to_string(),
            author: parts.get(2).copied().unwrap_or("").to_string(),
            last_commit: parts.get(3).copied().unwrap_or("").to_string(),
            name,
            parent: None,
        });
    }
    compute_parents(&repo, &mut branches);
    Ok(branches)
}

/// One commit row for the branch-detail card.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCommit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    pub rel_date: String,
}

/// Branch detail relative to the repo base (main/master): ahead/behind counts, recent
/// commits unique to the branch, and the files it changed. Powers the Queue page card.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchDetail {
    pub name: String,
    pub base: String,
    pub ahead: u32,
    pub behind: u32,
    pub commits: Vec<BranchCommit>,
    pub changed_files: Vec<String>,
    /// The same files with their git status letter (A added, M modified, D deleted, R renamed, ...), in the same order.
    pub changed_status: Vec<ChangedFile>,
}

#[derive(Debug, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub status: String,
}

pub fn branch_detail(repo: String, branch: String) -> Result<BranchDetail, String> {
    // Validate the branch is a real local ref before feeding it to git. This both
    // surfaces a clear error for a bad repo/branch (instead of a silently empty card)
    // and closes git option-injection: every ref below is the fully-qualified
    // `refs/heads/<name>` form, which can never be parsed as a `-`-leading option.
    let bref = format!("refs/heads/{branch}");
    if git_capture(&repo, &["rev-parse", "--verify", "--quiet", &bref]).is_none() {
        return Err(format!("unknown branch: {branch}"));
    }

    // Compare against main, else master — but never the branch itself.
    let base = ["main", "master"]
        .iter()
        .copied()
        .find(|&b| {
            b != branch.as_str()
                && git_capture(
                    &repo,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{b}"),
                    ],
                )
                .is_some()
        })
        .map(str::to_string)
        .unwrap_or_default();
    let baseref = format!("refs/heads/{base}");

    // ahead/behind via the symmetric range base...branch (left = base-only = behind,
    // right = branch-only = ahead). With no base (e.g. inspecting main itself) a branch
    // has nothing ahead of itself → leave both at 0.
    let (mut ahead, mut behind) = (0u32, 0u32);
    if !base.is_empty() {
        if let Some(counts) = git_capture(
            &repo,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{baseref}...{bref}"),
            ],
        ) {
            let mut it = counts.split_whitespace();
            behind = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            ahead = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        }
    }

    // Up to 20 commits unique to the branch (or its newest commits when there's no base).
    let range = if base.is_empty() {
        bref.clone()
    } else {
        format!("{baseref}..{bref}")
    };
    let log = git_capture(
        &repo,
        &["log", "-n", "20", "--format=%h\x1f%s\x1f%an\x1f%cr", &range],
    )
    .unwrap_or_default();
    let commits = log
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let p: Vec<&str> = l.split('\x1f').collect();
            BranchCommit {
                hash: p.first().copied().unwrap_or("").to_string(),
                subject: p.get(1).copied().unwrap_or("").to_string(),
                author: p.get(2).copied().unwrap_or("").to_string(),
                rel_date: p.get(3).copied().unwrap_or("").to_string(),
            }
        })
        .collect();

    // Files changed vs the merge-base with the base branch.
    let changed_files = if base.is_empty() {
        vec![]
    } else {
        git_capture(
            &repo,
            &["diff", "--name-only", &format!("{baseref}...{bref}")],
        )
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .map(|s| s.to_string())
        .collect()
    };

    // The same set with status letters; `R100\told\tnew` and `C..` keep the new path (what --name-only prints).
    let changed_status = if base.is_empty() {
        vec![]
    } else {
        git_capture(
            &repo,
            &["diff", "--name-status", &format!("{baseref}...{bref}")],
        )
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            let mut p = l.split('\t');
            let st = p.next()?.chars().next()?.to_string();
            let path = p.last()?.to_string();
            Some(ChangedFile { path, status: st })
        })
        .collect()
    };

    Ok(BranchDetail {
        name: branch,
        base,
        ahead,
        behind,
        commits,
        changed_files,
        changed_status,
    })
}

/// Both sides of one file in a branch's change set: the content at the merge-base with
/// `base` and at the branch tip. A side where the file doesn't exist is "" (added /
/// deleted). Refs are checked as `refs/heads/<name>` (no option injection); `path` must
/// be repo-relative without `..`.
pub fn git_branch_file_pair(
    repo: String,
    base: String,
    branch: String,
    path: String,
) -> Result<(String, String), String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('-')
        || path.split('/').any(|c| c == "..")
    {
        return Err("invalid path".into());
    }
    let refs: Vec<String> = [&base, &branch]
        .iter()
        .map(|b| format!("refs/heads/{b}"))
        .collect();
    for (name, r) in [&base, &branch].iter().zip(&refs) {
        if git_capture(&repo, &["rev-parse", "--verify", "--quiet", r]).is_none() {
            return Err(format!("unknown branch: {name}"));
        }
    }
    let mb = git_capture(&repo, &["merge-base", &refs[0], &refs[1]]).ok_or("no common ancestor")?;
    let show = |rev: &str| -> String {
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["show", &format!("{rev}:{path}")])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    Ok((show(&mb), show(&refs[1])))
}

fn git_capture(repo: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Real lineage: for each branch, parent = the other branch it most recently diverged
/// from (fewest commits on this branch since their merge-base), preferring the base
/// branch on ties. Capped for cost on big repos.
fn compute_parents(repo: &str, branches: &mut [GitBranchState]) {
    if branches.len() > 40 {
        return;
    }
    let names: Vec<String> = branches.iter().map(|b| b.name.clone()).collect();
    let base = names
        .iter()
        .find(|n| n.as_str() == "main")
        .or_else(|| names.iter().find(|n| n.as_str() == "master"))
        .cloned();
    for b in branches.iter_mut() {
        if Some(&b.name) == base.as_ref() {
            continue;
        }
        let mut best: Option<(String, u32)> = None;
        for cand in &names {
            if cand == &b.name {
                continue;
            }
            let Some(mb) = git_capture(repo, &["merge-base", &b.name, cand]) else {
                continue;
            };
            let count = git_capture(repo, &["rev-list", "--count", &format!("{mb}..{}", b.name)])
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(u32::MAX);
            // count == 0 means this branch's tip IS the merge-base → the candidate is a
            // descendant (child), not a parent. Skip it.
            if count == 0 {
                continue;
            }
            let cand_is_base = Some(cand) == base.as_ref();
            let better = match &best {
                None => true,
                Some((bn, bc)) => {
                    count < *bc || (count == *bc && cand_is_base && Some(bn) != base.as_ref())
                }
            };
            if better {
                best = Some((cand.clone(), count));
            }
        }
        b.parent = best.map(|(n, _)| n);
    }
}

/// Remove a git worktree (and its directory). Destructive — operator-confirmed in UI.
/// Runs from the main repo so it can remove a linked worktree by path.
pub fn remove_worktree(worktree: String) -> Result<String, String> {
    // The shared git dir lives in the main repo; derive the main worktree from it.
    let common = Command::new("git")
        .args([
            "-C",
            &worktree,
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ])
        .output()
        .map_err(|e| format!("git not found: {e}"))?;
    if !common.status.success() {
        return Err("not inside a git repository".into());
    }
    let common_dir = String::from_utf8_lossy(&common.stdout).trim().to_string();
    let main_repo = Path::new(&common_dir)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| worktree.clone());
    let out = Command::new("git")
        .args([
            "-C", &main_repo, "worktree", "remove", "--force", "--", &worktree,
        ])
        .output()
        .map_err(|e| format!("git worktree remove failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("removed worktree {worktree}"))
}

// ── File tree helpers ────────────────────────────────────────────────────────

/// `git status --porcelain` for a workspace root. Returns `(relative_path, status_char)` pairs
/// where status_char is "M" (modified), "A" (added/staged), or "?" (untracked).
pub async fn git_status(root: String) -> Result<Vec<(String, String)>, String> {
    // async subprocess (tokio::process) so a slow `git status` on a large root does
    // NOT block a tokio worker thread. The sync std::process variant occupied a
    // worker for the whole subprocess; with the 5s poll across N roots that starved
    // the shared pool and made unrelated fast commands (list_dir/read_file) queue
    // for ~10s (L31). tokio::process yields the worker while git runs.
    let output = tokio::process::Command::new("git")
        .args(["-C", &root, "status", "--porcelain"])
        .output()
        .await
        .map_err(|e| format!("git not found: {e}"))?;
    if !output.status.success() {
        // Not a git repo or other error — return empty list silently.
        return Ok(vec![]);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut result = Vec::new();
    for line in stdout.lines() {
        if line.len() < 3 {
            continue;
        }
        let x = line.chars().next().unwrap_or(' ');
        let y = line.chars().nth(1).unwrap_or(' ');
        let rel = line[3..]
            .trim_start_matches('"')
            .trim_end_matches('"')
            .to_string();
        let status = if x == '?' && y == '?' {
            "?"
        } else if x == 'A' || x == 'C' {
            "A"
        } else if x == 'M' || y == 'M' || x == 'R' {
            "M"
        } else if x == 'D' || y == 'D' {
            "D"
        } else {
            continue;
        };
        let abs = Path::new(&root).join(&rel).to_string_lossy().into_owned();
        result.push((abs, status.to_string()));
    }
    Ok(result)
}

/// Resolve a (possibly `~`- or cwd-relative) path and report what it is.
/// Used by the terminal path-link provider to linkify only real paths.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathKind {
    /// Absolute, `~`/relative-expanded path.
    pub resolved: String,
    /// "file" | "dir" | "none"
    pub kind: String,
}

/// Expand `~`, join a relative path onto `cwd`, and classify the target.
pub fn resolve_path_kind(path: String, cwd: Option<String>) -> PathKind {
    let raw = path.trim();
    let expanded: String = if raw == "~" {
        std::env::var("HOME").unwrap_or_else(|_| raw.to_string())
    } else if let Some(rest) = raw.strip_prefix("~/") {
        std::env::var("HOME")
            .map(|h| format!("{h}/{rest}"))
            .unwrap_or_else(|_| raw.to_string())
    } else {
        raw.to_string()
    };

    let p = Path::new(&expanded);
    let resolved_pb = if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(c) = cwd.as_deref().filter(|c| !c.is_empty()) {
        Path::new(c).join(&expanded)
    } else {
        p.to_path_buf()
    };

    let kind = if resolved_pb.is_dir() {
        "dir"
    } else if resolved_pb.is_file() {
        "file"
    } else {
        "none"
    };
    PathKind {
        resolved: resolved_pb.to_string_lossy().into_owned(),
        kind: kind.to_string(),
    }
}

/// Best-effort primary non-loopback IPv4 of this machine (for the bridge's
/// "listen on this LAN address" UI). Uses the connect-a-UDP-socket trick — no
/// packet is actually sent; the kernel just picks the source addr it would use.
///
/// The candidate is only returned if it is actually **bindable** (an assigned,
/// listenable interface address). If the trick yields nothing bindable — no
/// route, VPN quirk, stale addr — we fall back to `127.0.0.1` rather than
/// suggesting a phantom IP the user can't actually listen on.
pub fn local_ip() -> Result<String, String> {
    use std::net::{TcpListener, UdpSocket};
    const LOOPBACK: &str = "127.0.0.1";
    let candidate = (|| {
        let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
        // 8.8.8.8 is only used to select the outbound interface; nothing is sent.
        sock.connect("8.8.8.8:80").ok()?;
        Some(sock.local_addr().ok()?.ip())
    })();
    match candidate {
        // Verify it's a real, bindable interface address before suggesting it — and
        // never suggest a wildcard (the bridge refuses one anyway).
        Some(ip) if !ip.is_unspecified() && TcpListener::bind((ip, 0)).is_ok() => {
            Ok(ip.to_string())
        }
        _ => Ok(LOOPBACK.to_string()),
    }
}

/// Grant the webview's asset protocol (`convertFileSrc`/`asset://`) read access to ONE
/// file (PRD `file-viewer-dispatcher`) — the image/PDF viewer tabs call this before
/// rendering `<img>`/`<embed src=asset://...>`. File-scoped, not directory-scoped, so
/// opening one image never exposes its whole folder to the webview. No extra path
/// restriction beyond that: `read_file` already reads any local path unrestricted (this
/// is the equivalent operator-facing "show me this file" action, not an agent path).

/// What to tell the operator when macOS blocks a path.
///
/// macOS raises its privacy prompt the first time the app touches a protected
/// folder (Documents / Desktop / Downloads / iCloud / removable volumes). Once
/// that prompt is ANSWERED the decision is permanent — and if the answer was
/// "Don't Allow", the OS never prompts again: every read just returns EPERM
/// forever. There is no API to ask a second time. So the only honest thing to
/// show is where the switch actually lives.
fn access_denied_message(path: &str) -> String {
    format!(
        "macOS is blocking Muya from reading {path}. Grant access in \
         System Settings › Privacy & Security › Files and Folders (or turn on \
         Full Disk Access for Muya), then try again."
    )
}

/// Reported to the UI so a fresh install can explain itself instead of just
/// failing. `translocated` is the one that silently breaks everything.
#[derive(serde::Serialize)]
pub struct FileAccessStatus {
    pub translocated: bool,
    pub exe_path: String,
    pub folders: Vec<FolderAccess>,
    /// Translocated only: the bundle the user actually has on disk.
    pub original_path: Option<String>,
    /// Translocated only: the original has lost its quarantine flag (the startup
    /// sweep cleared it), so relaunching it runs in place — no move required.
    pub relaunch_fixes_it: bool,
}

#[derive(serde::Serialize)]
pub struct FolderAccess {
    pub name: String,
    pub path: String,
    pub granted: bool,
}

/// Strip `com.apple.quarantine` from our own bundle, every launch.
///
/// Not a one-time chore: the updater REPLACES the bundle in place, and a
/// replaced bundle can come back carrying the quarantine flag. A quarantined app
/// living anywhere outside /Applications gets App Translocation on its NEXT
/// launch — its permissions reset and its MCP helper path dies on quit.
///
/// Translocated launches are the case that matters most, and the flag has to come
/// off the ORIGINAL bundle, not the throwaway copy we are running from. macOS tells
/// us where that is (`app_location::original_bundle`). Once the flag is gone the
/// next launch runs in place, wherever the user keeps the app — no need for it to
/// be in /Applications.
///
/// Safe by construction: we are already running, so macOS has already assessed
/// and admitted this exact bundle (a translocated launch is a Gatekeeper-approved
/// launch of the original). Removing the flag from it grants nothing new.
///
/// Best-effort: a failure here is not worth blocking startup over; the
/// translocation notice in the UI covers what's left (e.g. a read-only disk image).
pub fn strip_own_quarantine() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = exe.to_string_lossy().into_owned();
    let Some(bundle) = bundle_root_from_exe(&exe) else {
        return;
    };
    let target = if path_is_translocated(&exe) {
        match crate::app_location::original_bundle(Path::new(&bundle)) {
            Some(orig) => orig.to_string_lossy().into_owned(),
            None => return,
        }
    } else {
        bundle
    };
    let _ = Command::new("/usr/bin/xattr")
        .args(["-d", "-r", "com.apple.quarantine", &target])
        .output();
}

/// The protected folders a workspace realistically lives in.
fn protected_folders(home: &str) -> Vec<(String, String)> {
    ["Documents", "Desktop", "Downloads"]
        .iter()
        .map(|n| ((*n).to_string(), format!("{home}/{n}")))
        .collect()
}

/// Report whether Muya can actually read the user's folders.
///
/// `probe = true` deliberately lists each folder, which is what raises macOS's
/// permission prompt. That is the point: the prompt should appear when the user
/// pressed a button that explains why, not at random later. Already-granted
/// folders raise nothing, and an already-denied folder returns EPERM silently
/// (macOS never re-asks once answered), so probing is safe to repeat.
pub fn file_access_status(probe: bool) -> FileAccessStatus {
    let exe_path = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let folders = if home.is_empty() {
        Vec::new()
    } else {
        protected_folders(&home)
            .into_iter()
            .map(|(name, path)| {
                // `read_dir` is the operation that actually needs the grant.
                let granted = probe && std::fs::read_dir(&path).is_ok();
                FolderAccess {
                    name,
                    path,
                    granted,
                }
            })
            .collect()
    };
    let translocated = path_is_translocated(&exe_path);
    let original = translocated
        .then(|| bundle_root_from_exe(&exe_path))
        .flatten()
        .and_then(|b| crate::app_location::original_bundle(Path::new(&b)));
    let relaunch_fixes_it = original
        .as_deref()
        .is_some_and(|o| o.exists() && !crate::app_location::has_quarantine(o));
    FileAccessStatus {
        translocated,
        exe_path,
        folders,
        original_path: original.map(|o| o.to_string_lossy().into_owned()),
        relaunch_fixes_it,
    }
}

/// `$1` = pid to outlive, `$2` = app to open, `$3` = opener. Arguments only — a
/// path with spaces or quotes can never become shell syntax.
const RELAUNCH_SCRIPT: &str =
    r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$3" "$2""#;

/// Quit, then reopen the ORIGINAL bundle behind a translocated launch.
///
/// Tauri's own restart re-executes `current_exe()` — the throwaway translocated
/// copy — which would just translocate again. Instead a detached shell waits for
/// this process to be gone (so the old broker can't unlink the new one's socket on
/// its way out) and then opens the original, which the startup sweep has already
/// de-quarantined, so it launches in place. The path is passed as an argument,
/// never spliced into the script.

/// Open macOS's privacy settings so the operator can grant folder access.
///
/// This is the app's ONLY recourse after a denial — see `access_denied_message`.
/// The pane anchor has moved between macOS releases, so the Files-and-Folders
/// anchor is tried first and the Privacy & Security pane is the fallback.
///
/// Deliberately NOT `open -g`. The first version backgrounded System Settings to
/// avoid stealing focus — but the user pressed a button whose entire purpose is
/// "show me that window", and it opened behind Muya where they could not see it.
/// The button looked broken. Focus-stealing is wrong when the app decides to do
/// it; it is the correct and expected result of a click that asks for it.
pub fn open_privacy_settings() -> Result<(), String> {
    const PANES: [&str; 2] = [
        "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders",
        "x-apple.systempreferences:com.apple.preference.security?Privacy",
    ];
    let mut last_err = String::new();
    for pane in PANES {
        match Command::new("open").arg(pane).status() {
            Ok(st) if st.success() => return Ok(()),
            Ok(st) => last_err = format!("open exited with {st}"),
            Err(e) => last_err = format!("open failed: {e}"),
        }
    }
    Err(format!("could not open privacy settings: {last_err}"))
}

/// Open the given path in Finder (macOS: `open -R <path>`).
pub fn reveal_in_finder(path: String) -> Result<(), String> {
    Command::new("open")
        .args(["-R", &path])
        .spawn()
        .map_err(|e| format!("open -R failed: {e}"))?;
    Ok(())
}

/// Rename a file or directory to a new name within the same parent directory.
pub fn rename_entry(old_path: String, new_name: String) -> Result<(), String> {
    let old_path = crate::validate::valid_mutable_path(&old_path)?;
    // new_name is a single component joined onto the parent — block traversal so a
    // rename can't move the entry outside its directory (e.g. "../../evil").
    let new_name = crate::validate::valid_name(&new_name, "new_name")?;
    let p = Path::new(&old_path);
    let parent = p.parent().ok_or("no parent directory")?;
    let new_path = parent.join(&new_name);
    std::fs::rename(&old_path, &new_path).map_err(|e| format!("rename failed: {e}"))
}

/// Delete a file or directory (recursive for directories).
pub fn delete_entry(path: String) -> Result<(), String> {
    let path = crate::validate::valid_mutable_path(&path)?;
    let p = Path::new(&path);
    if p.is_dir() {
        std::fs::remove_dir_all(p).map_err(|e| format!("remove dir failed: {e}"))
    } else {
        std::fs::remove_file(p).map_err(|e| format!("remove file failed: {e}"))
    }
}

// ── Claude Resources Viewer ──────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSkill {
    pub name: String,
    pub path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeAgent {
    pub name: String,
    pub path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeHook {
    pub name: String,
    pub path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeMcp {
    pub name: String,
    pub command: String,
    pub description: String,
    /// Which agent's config this server is registered in — "claude" or
    /// "opencode". The same server is commonly installed in both, and without
    /// this the two entries look like one duplicated row.
    pub agent: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeResources {
    pub skills: Vec<ClaudeSkill>,
    pub agents: Vec<ClaudeAgent>,
    pub hooks: Vec<ClaudeHook>,
    pub mcps: Vec<ClaudeMcp>,
}

/// Scan `~/.claude/{skills,agents,hooks}` and merge MCP JSON configs.
/// Returns a snapshot for the Resources Viewer tab.
pub fn list_claude_resources() -> Result<ClaudeResources, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    let claude = Path::new(&home).join(".claude");

    // --- Skills: immediate subdirectories of ~/.claude/skills/ ---
    let mut skills = Vec::new();
    let skills_dir = claude.join("skills");
    if let Ok(rd) = std::fs::read_dir(&skills_dir) {
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                skills.push(ClaudeSkill {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    path: path.to_string_lossy().into_owned(),
                });
            }
        }
    }

    // --- Agents: ~/.claude/agents/*.md ---
    let mut agents = Vec::new();
    let agents_dir = claude.join("agents");
    if let Ok(rd) = std::fs::read_dir(&agents_dir) {
        let mut entries: Vec<_> = rd
            .flatten()
            .filter(|e| e.path().extension().map(|x| x == "md").unwrap_or(false))
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            agents.push(ClaudeAgent {
                name,
                path: path.to_string_lossy().into_owned(),
            });
        }
    }

    // --- Hooks: ~/.claude/hooks/*.{sh,py,mjs} ---
    let mut hooks = Vec::new();
    let hooks_dir = claude.join("hooks");
    if let Ok(rd) = std::fs::read_dir(&hooks_dir) {
        let mut entries: Vec<_> = rd
            .flatten()
            .filter(|e| {
                let p = e.path();
                if !p.is_file() {
                    return false;
                }
                matches!(
                    p.extension().and_then(|x| x.to_str()),
                    Some("sh") | Some("py") | Some("mjs")
                )
            })
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            hooks.push(ClaudeHook {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: path.to_string_lossy().into_owned(),
            });
        }
    }

    // --- MCPs: merge ~/.claude/.mcp.json + ~/.claude/claude-config/mcp.json ---
    let mcp_paths = [
        claude.join(".mcp.json"),
        claude.join("claude-config").join("mcp.json"),
    ];
    let mut mcps: Vec<ClaudeMcp> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for mcp_path in &mcp_paths {
        if let Ok(content) = std::fs::read_to_string(mcp_path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                if let Some(servers) = val["mcpServers"].as_object() {
                    let mut sorted: Vec<_> = servers.iter().collect();
                    sorted.sort_by_key(|(k, _)| k.as_str());
                    for (name, cfg) in sorted {
                        if seen.contains(name) {
                            continue;
                        }
                        seen.insert(name.clone());
                        // D12: a row shows the program token or scheme + host, never arguments or a full URL.
                        let command = match (cfg["command"].as_str(), cfg["url"].as_str()) {
                            (Some(c), _) => crate::inventory::names::program_token(c),
                            (None, Some(u)) => crate::inventory::names::url_host(u),
                            (None, None) => String::new(),
                        };
                        let description = cfg["description"].as_str().unwrap_or("").to_string();
                        mcps.push(ClaudeMcp {
                            name: name.clone(),
                            command,
                            description,
                            agent: "claude".to_string(),
                        });
                    }
                }
            }
        }
    }

    mcps.extend(read_opencode_mcps());

    Ok(ClaudeResources {
        skills,
        agents,
        hooks,
        mcps,
    })
}

/// The MCP servers registered in opencode's config, for the Resources list.
///
/// Separate from the Claude loop because the shape is different — top-level
/// `mcp`, and the binary and its arguments in ONE `command` array rather than
/// Claude's `command` + `args` pair. Deduping against the Claude names would be
/// wrong: the same server installed in both really is two registrations, and an
/// operator debugging "why doesn't opencode see muya-mcp" needs to see which of
/// the two is missing.
fn read_opencode_mcps() -> Vec<ClaudeMcp> {
    let Ok(path) = opencode_config_path() else {
        return Vec::new();
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new(); // opencode not configured on this machine — normal
    };
    parse_opencode_mcps(&content)
}

/// The servers of an opencode configuration: opencode 2 writes them under `mcp.servers`, older ones directly under `mcp`, and
/// it reads both. An old server that is itself called "servers" has a `type`.
pub(crate) fn opencode_servers(root: &serde_json::Value) -> &serde_json::Value {
    let mcp = &root["mcp"];
    if opencode_nested(mcp) { &mcp["servers"] } else { mcp }
}

fn opencode_nested(mcp: &serde_json::Value) -> bool {
    mcp["servers"].is_object() && mcp["servers"]["type"].as_str().is_none()
}

/// Pure parse half of `read_opencode_mcps`, so the shape can be tested against a
/// real opencode config without reading the operator's actual file.
fn parse_opencode_mcps(content: &str) -> Vec<ClaudeMcp> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(content) else {
        return Vec::new();
    };
    let Some(servers) = opencode_servers(&val).as_object() else {
        return Vec::new();
    };
    let mut sorted: Vec<_> = servers.iter().collect();
    sorted.sort_by_key(|(k, _)| k.as_str());
    sorted
        .into_iter()
        .map(|(name, cfg)| {
            // D12: `command` is an array here; only the program token of its first element is shown.
            let command = match (cfg["command"].as_array(), cfg["url"].as_str()) {
                (Some(a), _) => a
                    .first()
                    .and_then(|x| x.as_str())
                    .map(crate::inventory::names::program_token)
                    .unwrap_or_default(),
                (None, Some(u)) => crate::inventory::names::url_host(u),
                (None, None) => String::new(),
            };
            let mut description = cfg["description"].as_str().unwrap_or("").to_string();
            // A disabled server still exists; hiding it would make it un-debuggable.
            if cfg["enabled"] == false || cfg["disabled"] == true {
                description = if description.is_empty() {
                    "disabled".to_string()
                } else {
                    format!("disabled — {description}")
                };
            }
            ClaudeMcp {
                name: name.clone(),
                command,
                description,
                agent: "opencode".to_string(),
            }
        })
        .collect()
}

// ── Marketplace ───────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketSkill {
    pub name: String,
    pub description: String,
    pub stars: String,
    pub author: String,
    pub github_url: String,
    pub featured: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketMcp {
    pub name: String,
    pub description: String,
    pub command: String,
    pub args: Vec<String>,
    pub source: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketResult {
    pub items: Vec<MarketMcp>,
    pub open_browser: bool,
}

/// Fetch skill listings from skillsmp.com.
/// Always prepends @st4unch featured skills at top, then adds query results (deduped).
pub async fn fetch_skill_marketplace(query: String) -> Result<Vec<MarketSkill>, String> {
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36")
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    // 1. Always fetch @st4unch featured skills at top
    let featured_html = fetch_skillsmp_page(&client, "st4unch").await;
    let featured = parse_skillsmp_html(&featured_html, true);
    let featured_names: std::collections::HashSet<String> =
        featured.iter().map(|s| s.name.clone()).collect();

    // 2. Fetch query-specific skills (skip if identical to "st4unch")
    let mut skills = featured;
    if !query.is_empty() && query.to_lowercase() != "st4unch" {
        let query_html = fetch_skillsmp_page(&client, &query).await;
        for s in parse_skillsmp_html(&query_html, false) {
            if !featured_names.contains(&s.name) {
                skills.push(s);
            }
        }
    }

    Ok(skills)
}

async fn fetch_skillsmp_page(client: &reqwest::Client, q: &str) -> String {
    match client
        .get("https://skillsmp.com/search")
        .query(&[("q", q)])
        .send()
        .await
    {
        Ok(resp) => resp.text().await.unwrap_or_default(),
        Err(_) => String::new(),
    }
}

fn parse_skillsmp_html(html: &str, featured: bool) -> Vec<MarketSkill> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let card_sel = Selector::parse("a[href*='/creators/']").unwrap();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for card in doc.select(&card_sel) {
        let href = card.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() || seen.contains(&href) {
            continue;
        }
        seen.insert(href.clone());
        let text: String = card
            .text()
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            continue;
        }
        let parts: Vec<&str> = href.trim_matches('/').split('/').collect();
        let name = parts.last().copied().unwrap_or("unknown").to_string();
        let author = parts.get(1).copied().unwrap_or("").to_string();
        let github_url = if parts.len() >= 4 {
            format!("https://github.com/{}/{}", parts[2], parts[3])
        } else {
            String::new()
        };
        let stars = text
            .split_whitespace()
            .find(|t| {
                (t.ends_with('k') && t[..t.len() - 1].parse::<f64>().is_ok())
                    || t.parse::<u64>().is_ok()
            })
            .unwrap_or("—")
            .to_string();
        let description = text
            .trim_start_matches(name.as_str())
            .trim_start_matches(author.as_str())
            .trim_start_matches(stars.as_str())
            .trim()
            .chars()
            .take(120)
            .collect::<String>();
        out.push(MarketSkill {
            name,
            description,
            stars,
            author,
            github_url,
            featured,
        });
        if out.len() >= 50 {
            break;
        }
    }
    out
}

/// Fetch MCP listings from glama.ai public JSON API.
/// Returns items with name/description/source (glama page URL).
/// command/args are empty — user opens source link to get install instructions.
pub async fn fetch_mcp_marketplace(query: String) -> Result<MarketResult, String> {
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36")
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let mut req = client
        .get("https://glama.ai/api/mcp/v1/servers")
        .query(&[("first", "40")]);
    if !query.is_empty() {
        req = req.query(&[("search", &query)]);
    }

    if let Ok(resp) = req.send().await {
        if resp.status().is_success() {
            if let Ok(body) = resp.text().await {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                    let items = parse_glama_mcp_json(&json);
                    if !items.is_empty() {
                        return Ok(MarketResult {
                            items,
                            open_browser: false,
                        });
                    }
                }
            }
        }
    }

    Ok(MarketResult {
        items: Vec::new(),
        open_browser: true,
    })
}

fn parse_glama_mcp_json(json: &serde_json::Value) -> Vec<MarketMcp> {
    let mut items = Vec::new();
    if let Some(arr) = json["servers"].as_array() {
        for item in arr.iter().take(50) {
            let name = item["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            let description = item["description"].as_str().unwrap_or("").to_string();
            let source = item["url"]
                .as_str()
                .unwrap_or("https://glama.ai/mcp/servers")
                .to_string();
            items.push(MarketMcp {
                name,
                description,
                command: String::new(),
                args: Vec::new(),
                source,
            });
        }
    }
    items
}

/// Clone a skill from GitHub into ~/.claude/skills/<name>/.
pub fn install_skill(name: String, github_url: String) -> Result<(), String> {
    install_skill_for(name, github_url, ".claude/skills")
}

pub fn install_codex_skill(name: String, github_url: String) -> Result<(), String> {
    install_skill_for(name, github_url, ".agents/skills")
}

/// opencode loads user skills from `~/.config/opencode/skills/<name>/` (the folder its own install creates).
pub fn install_opencode_skill(name: String, github_url: String) -> Result<(), String> {
    install_skill_for(name, github_url, ".config/opencode/skills")
}

fn install_skill_for(name: String, github_url: String, directory: &str) -> Result<(), String> {
    let name = crate::validate::valid_name(&name, "name")?;
    let github_url = crate::validate::valid_git_url(&github_url)?;
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    let dest = Path::new(&home).join(directory).join(&name);
    if dest.exists() {
        return Err(format!("~/{directory}/{name} already exists"));
    }
    // `--` ends option parsing so the URL/dest can never be read as a git flag.
    let out = Command::new("git")
        .args(["clone", "--depth=1", "--"])
        .arg(&github_url)
        .arg(dest.to_string_lossy().as_ref())
        .output()
        .map_err(|e| format!("git not found: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

/// Merge an MCP entry into the user's Claude config (`~/.claude.json`, user scope,
/// deduped by name). Claude Code reads user-scope MCP servers from `~/.claude.json`
/// — NOT `~/.claude/.mcp.json`, which it ignores — so entries must land here to be
/// visible to spawned `claude` sessions.
///
/// This file holds the user's ENTIRE Claude configuration (projects, auth, history),
/// so the merge is deliberately conservative: an existing-but-unparseable file is a
/// hard error (never overwrite it), every other key is preserved via a Value
/// round-trip, and the write is atomic (temp + rename) so a crash can't truncate it.
pub fn install_mcp(name: String, command: String, args: Vec<String>) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    let cfg_path = Path::new(&home).join(".claude.json");
    install_mcp_at(&cfg_path, name, command, args)
}

/// Remove an MCP server entry by name from `~/.claude.json` (no-op if absent). Used to
/// migrate a renamed server (drop the stale key) without disturbing any other config.
pub fn remove_mcp(name: String) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    let cfg_path = Path::new(&home).join(".claude.json");
    remove_mcp_at(&cfg_path, &name)
}

/// Remove `name` only when its `command` is Muya's own legacy helper (`muya-ssh-mcp`):
/// a user's unrelated server that happens to share the old name is left alone.
pub fn remove_legacy_muya_mcp(name: &str) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    remove_legacy_muya_mcp_at(&Path::new(&home).join(".claude.json"), name)
}

fn remove_legacy_muya_mcp_at(cfg_path: &Path, name: &str) -> Result<(), String> {
    let Ok(content) = std::fs::read_to_string(cfg_path) else {
        return Ok(());
    };
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Ok(()); // not ours to judge; remove_mcp_at would refuse too
    };
    let ours = root["mcpServers"][name]["command"]
        .as_str()
        .and_then(|c| Path::new(c).file_name())
        .is_some_and(|f| f == "muya-ssh-mcp");
    if ours {
        remove_mcp_at(cfg_path, name)
    } else {
        Ok(())
    }
}

fn remove_mcp_at(cfg_path: &Path, name: &str) -> Result<(), String> {
    if !cfg_path.exists() {
        return Ok(());
    }
    let content = std::fs::read_to_string(cfg_path).map_err(|e| e.to_string())?;
    let mut root: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("~/.claude.json is not valid JSON — refusing to modify it: {e}"))?;
    let removed = root
        .get_mut("mcpServers")
        .and_then(|s| s.as_object_mut())
        .map(|servers| servers.remove(name).is_some())
        .unwrap_or(false);
    if !removed {
        return Ok(()); // nothing to do — never rewrite the file needlessly
    }
    let out = serde_json::to_vec_pretty(&root).map_err(|e| e.to_string())?;
    crate::credstore::atomic_write(cfg_path, &out)
}

/// Path-injectable core of `install_mcp` so tests never touch the real
/// `~/.claude.json`. Production always goes through `install_mcp` (default path).
fn install_mcp_at(
    cfg_path: &Path,
    name: String,
    command: String,
    args: Vec<String>,
) -> Result<(), String> {
    let name = crate::validate::valid_name(&name, "name")?;
    // command is executed by Claude Code later — require a non-empty, non-NUL value.
    let command = crate::validate::clean_arg(&command, "command", true)?;

    let mut root: serde_json::Value = if cfg_path.exists() {
        let content = std::fs::read_to_string(cfg_path).map_err(|e| e.to_string())?;
        // Refuse to touch a config we can't parse — replacing it with a fresh object
        // would destroy the user's projects/auth/history.
        serde_json::from_str(&content)
            .map_err(|e| format!("~/.claude.json is not valid JSON — refusing to modify it: {e}"))?
    } else {
        serde_json::json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or("~/.claude.json is not a JSON object")?;
    // Create mcpServers only if absent; never disturb the other top-level keys.
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("~/.claude.json 'mcpServers' is not an object")?;

    let args_json: Vec<serde_json::Value> = args.iter().map(|a| serde_json::json!(a)).collect();
    servers.insert(
        name,
        serde_json::json!({ "command": command, "args": args_json }),
    );

    let out = serde_json::to_vec_pretty(&root).map_err(|e| e.to_string())?;
    // Atomic temp+rename (shared with credstore) — a mid-write crash can never leave
    // the user's Claude config truncated.
    crate::credstore::atomic_write(cfg_path, &out)
}

/// Where opencode reads its configuration (global scope).
fn opencode_config_path() -> Result<std::path::PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    Ok(Path::new(&home).join(".config/opencode/opencode.json"))
}

/// Merge an MCP entry into the user's opencode config.
///
/// Same guarantees as `install_mcp_at` for Claude — preserve every other key,
/// refuse to touch an unparseable file, write atomically — but a DIFFERENT shape,
/// which is the whole reason this cannot reuse that function:
///
/// ```json
/// { "mcp": { "muya-mcp": { "type": "local",
///                            "command": ["/path/to/bin", "arg"],
///                            "enabled": true } } }
/// ```
///
/// versus Claude's `mcpServers.<name> = {command, args}`. Three differences:
/// the top-level key is `mcp`, the binary and its arguments live in ONE array,
/// and there is an explicit `type` discriminator (`local` vs `remote`).
///
/// Preserving the rest is not hypothetical: the config that prompted this work
/// already had an unrelated `mcp.pencil` server in it.
pub fn install_opencode_mcp(
    name: String,
    command: String,
    args: Vec<String>,
) -> Result<(), String> {
    install_opencode_mcp_at(&opencode_config_path()?, name, command, args)
}

pub(crate) fn install_opencode_mcp_at(
    cfg_path: &Path,
    name: String,
    command: String,
    args: Vec<String>,
) -> Result<(), String> {
    let name = crate::validate::valid_name(&name, "name")?;
    let command = crate::validate::clean_arg(&command, "command", true)?;

    let mut root: serde_json::Value = if cfg_path.exists() {
        let content = std::fs::read_to_string(cfg_path).map_err(|e| e.to_string())?;
        serde_json::from_str(&content).map_err(|e| {
            format!(
                "{} is not valid JSON — refusing to modify it: {e}",
                cfg_path.display()
            )
        })?
    } else {
        serde_json::json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or("opencode.json is not a JSON object")?;
    let mcp = obj.entry("mcp").or_insert_with(|| serde_json::json!({}));
    let nested = opencode_nested(mcp);
    let servers = if nested { &mut mcp["servers"] } else { mcp }
        .as_object_mut()
        .ok_or("opencode.json 'mcp' is not an object")?;

    // command + args in ONE array — opencode has no separate `args` field.
    let mut argv: Vec<serde_json::Value> = vec![serde_json::json!(command)];
    argv.extend(args.iter().map(|a| serde_json::json!(a)));
    let mut server = serde_json::json!({ "type": "local", "command": argv });
    if !nested {
        server["enabled"] = true.into();
    }
    servers.insert(name, server);

    // Create the directory: unlike ~/.claude.json, this config lives in a nested
    // path that need not exist yet on a machine where opencode has never run.
    if let Some(dir) = cfg_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let out = serde_json::to_vec_pretty(&root).map_err(|e| e.to_string())?;
    crate::credstore::atomic_write(cfg_path, &out)
}

const MUYA_PLUGIN_INSTALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Pure decision: does a failed `claude plugin` invocation's combined output actually
/// mean "already added/installed" (idempotent success), given the process succeeded
/// or failed? Extracted so the idempotency rule is unit-testable without spawning a
/// real `claude` process.
fn is_idempotent_success(exit_success: bool, stdout: &str, stderr: &str) -> bool {
    if exit_success {
        return true;
    }
    format!("{stdout} {stderr}")
        .to_lowercase()
        .contains("already")
}

/// Run a single `claude plugin ...` subcommand and treat "already added/installed"
/// as success — the whole point of `install_muya_plugin` is idempotent end-state,
/// not "did this exact invocation do fresh work".
fn run_claude_plugin_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("claude CLI not runnable at '{bin}': {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if is_idempotent_success(out.status.success(), &stdout, &stderr) {
        return Ok(stdout);
    }
    Err(if stderr.is_empty() { stdout } else { stderr })
}

/// The *Install* button for Claude Code: names Muya's helper in Claude's configuration (the tools), then installs the plugin
/// (their guide). The plugin comes from GitHub and needs git, which a new Mac does not have; the tools work without it.
pub async fn install_muya_in_claude(helper: std::path::PathBuf) -> Result<String, String> {
    // MUST use the resolver, not a bare "claude": a macOS GUI app launched from Finder/Dock inherits a minimal PATH without
    // ~/.local/bin or Homebrew. Capability, not path: an older `claude` may answer `--version` but not know `plugin`.
    let bin = tokio::task::spawn_blocking(|| crate::agents::claude_bin_supporting(&["plugin", "--help"]))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("no claude CLI with plugin support found — update Claude Code")?;
    let connected = helper.is_file();
    if connected {
        install_mcp(crate::agent_setup::ENTRY.into(), helper.to_string_lossy().into_owned(), vec![])?;
    }
    claude_install_report(connected, install_muya_plugin(bin).await)
}

fn claude_install_report(connected: bool, plugin: Result<String, String>) -> Result<String, String> {
    match (connected, plugin) {
        (true, Ok(m)) => Ok(format!("{m} Muya's tools are connected to Claude.")),
        (true, Err(e)) => Ok(format!("Muya's tools are connected to Claude. Their guide (the plugin) could not be installed: {e}")),
        (false, r) => r,
    }
}

/// Install of Muya's own Claude Code plugin (`muya-mcp` — teaches Claude
/// how to use Muya's SSH/session MCP tools). Equivalent to the operator typing:
///   claude plugin marketplace add st4unch/muya
///   claude plugin install muya-mcp@muya
/// Both `claude` subprocess calls are blocking, so they run on the blocking pool
/// (never the tokio worker pool — see muya-agent skill §3 / lessons L16, L31) with a
/// wall-clock timeout so a hung/prompting `claude` process can't leave the Marketplace
/// panel's Install button spinning forever.
async fn install_muya_plugin(bin: String) -> Result<String, String> {
    let work = tokio::task::spawn_blocking(move || -> Result<String, String> {
        run_claude_plugin_cmd(&bin, &["plugin", "marketplace", "add", "st4unch/muya"])?;
        run_claude_plugin_cmd(&bin, &["plugin", "install", "muya-mcp@muya"])?;
        Ok("muya-mcp plugin installed.".to_string())
    });

    match tokio::time::timeout(MUYA_PLUGIN_INSTALL_TIMEOUT, work).await {
        Ok(join_result) => join_result.map_err(|e| format!("install task panicked: {e}"))?,
        Err(_) => Err(format!(
            "timed out after {}s waiting for the claude CLI",
            MUYA_PLUGIN_INSTALL_TIMEOUT.as_secs()
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn branch_file_pair_sides() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().to_str().unwrap().to_string();
        let git = |a: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&r)
                    .args(a)
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "{a:?}"
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
        std::fs::write(d.path().join("gone.txt"), "bye\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        git(&["checkout", "-qb", "feat"]);
        std::fs::write(d.path().join("a.txt"), "two\n").unwrap();
        std::fs::write(d.path().join("new.txt"), "hi\n").unwrap();
        std::fs::remove_file(d.path().join("gone.txt")).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "feat"]);
        let pair =
            |p: &str| git_branch_file_pair(r.clone(), "main".into(), "feat".into(), p.into());
        assert_eq!(pair("a.txt").unwrap(), ("one\n".into(), "two\n".into()));
        assert_eq!(pair("new.txt").unwrap(), ("".into(), "hi\n".into()));
        assert_eq!(pair("gone.txt").unwrap(), ("bye\n".into(), "".into()));
        assert!(pair("../x").is_err());
        assert!(pair("/etc/passwd").is_err());
        assert!(git_branch_file_pair(
            r.clone(),
            "--output=/tmp/x".into(),
            "feat".into(),
            "a.txt".into()
        )
        .is_err());
    }

    #[test]
    fn view_bytes_reads_files_and_refuses_dirs_and_oversize() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join(".hidden").join("pic.png");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, [0x89, b'P', b'N', b'G', 0, 1, 2]).unwrap();
        // Dot-folders are fine here (the asset protocol scope refused them).
        assert_eq!(
            read_view_bytes(&f, 1024).unwrap(),
            vec![0x89, b'P', b'N', b'G', 0, 1, 2]
        );
        assert!(read_view_bytes(dir.path(), 1024)
            .unwrap_err()
            .contains("not a file"));
        assert!(read_view_bytes(&f, 3).unwrap_err().contains("too large"));
        assert!(read_view_bytes(&dir.path().join("nope.pdf"), 1024)
            .unwrap_err()
            .contains("cannot open"));
    }
    use super::*;

    // The relauncher must not open the new copy while the old one is still alive
    // (its broker would unlink the new socket on the way out), and a hostile path
    // must reach the opener as one argument, not as shell code.
    #[test]
    fn relauncher_waits_for_the_old_process_and_passes_the_path_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("opened");
        let opener = dir.path().join("opener.sh");
        std::fs::write(
            &opener,
            format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", out.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut old = std::process::Command::new("/bin/sleep")
            .arg("1")
            .spawn()
            .unwrap();
        let app = r#"/Users/x/My "Apps"; rm -rf ~/Muya.app"#;
        let start = std::time::Instant::now();
        let mut sh = std::process::Command::new("/bin/sh")
            .args(["-c", RELAUNCH_SCRIPT, "t", &old.id().to_string(), app])
            .arg(&opener)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            !out.exists(),
            "opened while the old process was still alive"
        );
        old.wait().unwrap();
        sh.wait().unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(900));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), app);
    }

    #[test]
    fn translocation_is_detected_from_the_executable_path() {
        // The real shape macOS hands a downloaded app that was launched from
        // outside a trusted install location. The UUID changes every launch,
        // which is exactly why privacy grants never stick.
        assert!(path_is_translocated(
            "/private/var/folders/96/xk_1/T/AppTranslocation/9F0C1B2A-0000-4E11-9C3E-AAAABBBBCCCC/d/Muya.app/Contents/MacOS/muya"
        ));
        // Normal install locations must never be reported as translocated —
        // a false positive would nag every correctly-installed user forever.
        for ok in [
            "/Applications/Muya.app/Contents/MacOS/muya",
            "/Users/someone/Applications/Muya.app/Contents/MacOS/muya",
            "/Users/someone/Desktop/Muya.app/Contents/MacOS/muya",
            "/Users/someone/Documents/claude-control-plane/src-tauri/target/debug/muya",
        ] {
            assert!(!path_is_translocated(ok), "false positive on {ok}");
        }
        assert!(!path_is_translocated(""));
    }

    #[test]
    fn bundle_root_is_found_only_for_real_app_bundles() {
        assert_eq!(
            bundle_root_from_exe("/Applications/Muya.app/Contents/MacOS/muya").as_deref(),
            Some("/Applications/Muya.app")
        );
        // A bare binary (cargo run, test harness) has no bundle — we must never
        // run xattr against some unrelated parent directory.
        assert_eq!(
            bundle_root_from_exe("/Users/x/proj/target/debug/muya"),
            None
        );
        assert_eq!(bundle_root_from_exe("muya"), None);
        assert_eq!(bundle_root_from_exe(""), None);
    }

    #[test]
    fn protected_folders_are_the_three_tcc_gated_ones_under_home() {
        let f = protected_folders("/Users/someone");
        let names: Vec<&str> = f.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Documents", "Desktop", "Downloads"]);
        assert_eq!(f[0].1, "/Users/someone/Documents");
    }

    use super::*;
    use crate::testutil::*;

    /// LIVE check against this machine's ACTUAL opencode config — on a COPY, so
    /// the operator's file is never touched. Run with:
    ///     cargo test --lib fs::tests::live -- --ignored --nocapture
    #[test]
    #[ignore = "requires a real ~/.config/opencode/opencode.json"]
    fn live_install_preserves_the_operators_real_opencode_config() {
        let real = opencode_config_path().unwrap();
        if !real.exists() {
            println!("no opencode config on this machine — nothing to check");
            return;
        }
        let before = std::fs::read_to_string(&real).unwrap();
        let before_json: serde_json::Value = serde_json::from_str(&before).unwrap();
        let existing: Vec<String> = before_json["mcp"]
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        println!("real config servers before: {existing:?}");

        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("opencode.json");
        std::fs::write(&copy, &before).unwrap();

        install_opencode_mcp_at(&copy, "muya-mcp".into(), "/tmp/muya-ssh-mcp".into(), vec![])
            .unwrap();

        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&copy).unwrap()).unwrap();
        println!(
            "after: {:?}",
            after["mcp"]
                .as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>())
        );

        // Every server the operator already had must still be there, byte-identical.
        for name in &existing {
            assert_eq!(
                after["mcp"][name], before_json["mcp"][name],
                "existing server '{name}' was modified"
            );
        }
        assert_eq!(after["mcp"]["muya-mcp"]["type"], "local");
        assert_eq!(after["mcp"]["muya-mcp"]["command"][0], "/tmp/muya-ssh-mcp");
    }

    #[test]
    fn opencode_mcps_are_read_from_the_real_config_shape() {
        // Byte-for-byte the operator's actual ~/.config/opencode/opencode.json at
        // the time this feature was written (only the home path anonymised). If
        // opencode's format assumptions are wrong, this is where it shows.
        let mcps = parse_opencode_mcps(REAL_OPENCODE_CONFIG);
        assert_eq!(mcps.len(), 1);
        assert_eq!(mcps[0].name, "pencil");
        assert_eq!(mcps[0].agent, "opencode");
        // PRD resources-inventory D12: only the program token of the first array element is
        // shown; the arguments (`--app ...`) never reach the list.
        assert_eq!(
            mcps[0].command,
            "/Users/someone/.pencil/mcp/out/mcp-server-darwin-arm64"
        );
    }

    #[test]
    fn a_disabled_opencode_server_is_shown_as_disabled_not_hidden() {
        // Hiding it would make "why isn't my server working" undebuggable from
        // the UI — the row is exactly what the operator needs to see.
        let mcps = parse_opencode_mcps(
            r#"{"mcp":{"x":{"type":"local","command":["/bin/true"],"enabled":false}}}"#,
        );
        assert_eq!(mcps.len(), 1);
        assert!(
            mcps[0].description.contains("disabled"),
            "{:?}",
            mcps[0].description
        );
    }

    #[test]
    fn a_missing_or_unreadable_opencode_config_yields_no_rows() {
        // Not having opencode is the normal case, not an error worth surfacing.
        assert!(parse_opencode_mcps("").is_empty());
        assert!(parse_opencode_mcps("{ not json").is_empty());
        assert!(parse_opencode_mcps(r#"{"other":1}"#).is_empty());
    }

    #[test]
    fn opencode_2_keeps_its_servers_one_level_deeper() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("opencode.json");
        std::fs::write(&f, r#"{"mcp":{"servers":{"mine":{"type":"local","command":["/bin/cat"],"disabled":true}}}}"#).unwrap();
        install_opencode_mcp_at(&f, "muya-mcp".into(), "/opt/x/muya-ssh-mcp".into(), vec![]).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["mcp"].as_object().unwrap().len(), 1, "{text}");
        assert_eq!(v["mcp"]["servers"]["muya-mcp"], serde_json::json!({"type":"local","command":["/opt/x/muya-ssh-mcp"]}));
        assert_eq!(v["mcp"]["servers"]["mine"]["disabled"], true);
        let seen = parse_opencode_mcps(&text);
        assert_eq!(seen.iter().map(|m| (m.name.as_str(), m.description.as_str())).collect::<Vec<_>>(), [("mine", "disabled"), ("muya-mcp", "")]);
        // An old configuration may have a server of that name.
        assert_eq!(parse_opencode_mcps(r#"{"mcp":{"servers":{"type":"local","command":["/bin/cat"]}}}"#)[0].name, "servers");
    }

    // ----- install_opencode_mcp: opencode's different config shape -----

    /// The real config from the machine this feature was written on. It already
    /// had an unrelated MCP server in it, which is exactly what must survive.
    const REAL_OPENCODE_CONFIG: &str = r#"{
  "mcp": {
    "pencil": {
      "command": [
        "/Users/someone/.pencil/mcp/out/mcp-server-darwin-arm64",
        "--app",
        "visual_studio_code"
      ],
      "enabled": true,
      "type": "local"
    }
  }
}"#;

    #[test]
    fn install_opencode_mcp_writes_opencodes_shape_not_claudes() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".config/opencode/opencode.json");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, REAL_OPENCODE_CONFIG).unwrap();

        install_opencode_mcp_at(
            &cfg,
            "muya-mcp".into(),
            "/Applications/Muya.app/Contents/MacOS/muya-ssh-mcp".into(),
            vec![],
        )
        .unwrap();

        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();

        // opencode's shape: top-level `mcp`, command is ONE array, explicit type.
        assert_eq!(v["mcp"]["muya-mcp"]["type"], "local");
        assert_eq!(v["mcp"]["muya-mcp"]["enabled"], true);
        assert_eq!(
            v["mcp"]["muya-mcp"]["command"][0],
            "/Applications/Muya.app/Contents/MacOS/muya-ssh-mcp"
        );
        // Claude's spelling must NOT appear — writing mcpServers/args here would
        // produce a file opencode silently ignores.
        assert!(v.get("mcpServers").is_none());
        assert!(v["mcp"]["muya-mcp"].get("args").is_none());

        // The operator's existing server is untouched.
        assert_eq!(v["mcp"]["pencil"]["command"][1], "--app");
        assert_eq!(v["mcp"]["pencil"]["enabled"], true);
    }

    #[test]
    fn install_opencode_mcp_folds_args_into_the_command_array() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("opencode.json");
        install_opencode_mcp_at(
            &cfg,
            "x".into(),
            "npx".into(),
            vec!["-y".into(), "some-mcp".into()],
        )
        .unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(
            v["mcp"]["x"]["command"],
            serde_json::json!(["npx", "-y", "some-mcp"])
        );
    }

    #[test]
    fn install_opencode_mcp_creates_the_config_and_its_directory() {
        // opencode may never have run on this machine, so the nested config dir
        // need not exist — a plain write would fail with ENOENT.
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("fresh/.config/opencode/opencode.json");
        install_opencode_mcp_at(&cfg, "muya-mcp".into(), "/bin/true".into(), vec![]).unwrap();
        assert!(cfg.exists());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(v["mcp"]["muya-mcp"]["type"], "local");
    }

    #[test]
    fn install_opencode_mcp_refuses_to_clobber_an_unparseable_config() {
        // This file holds the operator's whole opencode setup. Replacing it with a
        // fresh object because we could not read it would destroy their config.
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("opencode.json");
        std::fs::write(&cfg, "{ this is not json").unwrap();
        let err = install_opencode_mcp_at(&cfg, "muya-mcp".into(), "/bin/true".into(), vec![])
            .unwrap_err();
        assert!(err.contains("refusing to modify"), "{err}");
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "{ this is not json");
    }

    // ----- install_mcp: merges into ~/.claude.json safely -----

    #[test]
    fn install_mcp_merges_and_preserves_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude.json");
        // A realistic config: other top-level keys + an existing MCP server.
        std::fs::write(
            &cfg,
            r#"{"numStartups":42,"mcpServers":{"blender":{"command":"uvx","args":["blender-mcp"]}}}"#,
        )
        .unwrap();

        install_mcp_at(
            &cfg,
            "muya-ssh".into(),
            "/path/to/muya-ssh-mcp".into(),
            vec![],
        )
        .unwrap();

        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        // Our entry landed…
        assert_eq!(
            v["mcpServers"]["muya-ssh"]["command"],
            "/path/to/muya-ssh-mcp"
        );
        // …the pre-existing server is untouched…
        assert_eq!(v["mcpServers"]["blender"]["command"], "uvx");
        // …and unrelated top-level keys are preserved (not wiped).
        assert_eq!(v["numStartups"], 42);
    }

    #[test]
    fn legacy_mcp_entry_removed_only_when_it_is_muyas() {
        let d = tempfile::tempdir().unwrap();
        let cfg = d.path().join(".claude.json");
        std::fs::write(
            &cfg,
            r#"{"mcpServers":{"muya-ssh":{"command":"/opt/tools/my-own-server"}}}"#,
        )
        .unwrap();
        remove_legacy_muya_mcp_at(&cfg, "muya-ssh").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert!(
            v["mcpServers"]["muya-ssh"].is_object(),
            "a user's own entry is kept"
        );
        std::fs::write(&cfg, r#"{"mcpServers":{"muya-ssh":{"command":"/Applications/Muya.app/Contents/MacOS/muya-ssh-mcp"}}}"#).unwrap();
        remove_legacy_muya_mcp_at(&cfg, "muya-ssh").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert!(
            v["mcpServers"].get("muya-ssh").is_none(),
            "Muya's legacy entry is removed"
        );
    }

    #[test]
    fn install_mcp_creates_config_when_absent() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude.json");
        install_mcp_at(&cfg, "muya-ssh".into(), "/x/muya-ssh-mcp".into(), vec![]).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["muya-ssh"]["command"], "/x/muya-ssh-mcp");
    }

    // The critical safety property: an existing but unparseable config is NEVER
    // overwritten — refuse and leave the user's Claude config exactly as it was.
    #[test]
    fn install_mcp_refuses_to_clobber_unparseable_config() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude.json");
        let junk = "{ this is not valid json ";
        std::fs::write(&cfg, junk).unwrap();
        let err = install_mcp_at(&cfg, "muya-ssh".into(), "/x/muya-ssh-mcp".into(), vec![])
            .expect_err("must refuse an unparseable config");
        assert!(err.contains("refusing to modify"), "unexpected: {err}");
        // The original bytes survive untouched.
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), junk);
    }

    // ----- remove_mcp: migration drops the stale key, preserves everything else -----

    #[test]
    fn remove_mcp_drops_target_and_preserves_rest() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude.json");
        std::fs::write(
            &cfg,
            r#"{"numStartups":7,"mcpServers":{"muya-ssh":{"command":"/x/muya-ssh-mcp","args":[]},"blender":{"command":"uvx","args":["blender-mcp"]}}}"#,
        )
        .unwrap();
        remove_mcp_at(&cfg, "muya-ssh").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert!(
            v["mcpServers"].get("muya-ssh").is_none(),
            "stale key removed"
        );
        assert_eq!(v["mcpServers"]["blender"]["command"], "uvx");
        assert_eq!(v["numStartups"], 7);
    }

    #[test]
    fn remove_mcp_noop_when_absent_or_no_config() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join(".claude.json");
        // No file at all → Ok, nothing created.
        remove_mcp_at(&cfg, "muya-ssh").unwrap();
        assert!(!cfg.exists());
        // File without the key → untouched.
        std::fs::write(&cfg, r#"{"mcpServers":{"blender":{"command":"uvx"}}}"#).unwrap();
        remove_mcp_at(&cfg, "muya-ssh").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["blender"]["command"], "uvx");
    }

    // ----- pure-function unit tests (no I/O) -----

    #[test]
    fn branch_kind_classifies() {
        assert_eq!(branch_kind("main", false), "PRD");
        assert_eq!(branch_kind("release/1.0", false), "PRD");
        assert_eq!(branch_kind("feature/x", false), "WIP");
        assert_eq!(branch_kind("fix/y", false), "WIP");
        assert_eq!(branch_kind("random", false), "OPEN");
        // main always PRD even if (oddly) checked out in a worktree.
        assert_eq!(branch_kind("main", true), "PRD");
        // No naming convention, but a worktree has it checked out → WIP.
        // This is the real fix: branches like "dev" or "backup/x" that don't
        // follow feature/fix/... prefixes still surface as WIP when a worktree
        // (an active agent's workspace) is on them.
        assert_eq!(branch_kind("dev", true), "WIP");
        assert_eq!(branch_kind("backup/pre-security-redact", true), "WIP");
        // Same names, no worktree → falls back to OPEN (no prefix match).
        assert_eq!(branch_kind("dev", false), "OPEN");
        assert_eq!(branch_kind("backup/pre-security-redact", false), "OPEN");
    }

    #[test]
    fn worktree_branches_lists_primary_and_linked() {
        let r = init_repo();
        run_git(&r.path, &["switch", "-c", "feature/wt-detect"]);
        put_file(&r.path, "f.txt", "x");
        run_git(&r.path, &["add", "."]);
        run_git(&r.path, &["commit", "-m", "wip"]);
        let set = worktree_branches(&r.path);
        assert!(
            set.contains("feature/wt-detect"),
            "expected primary worktree's checked-out branch in set, got {set:?}"
        );
    }

    #[test]
    fn track_to_status_maps() {
        assert_eq!(track_to_status(""), "synced");
        assert_eq!(track_to_status("[ahead 2]"), "ahead");
        assert_eq!(track_to_status("[behind 1]"), "synced");
        assert_eq!(track_to_status("[ahead 1, behind 3]"), "diverged");
    }

    // ----- hermetic git integration tests (temp repos) -----

    #[test]
    fn list_dir_sorts_dirs_first() {
        let r = init_repo();
        std::fs::create_dir(Path::new(&r.path).join("zdir")).unwrap();
        put_file(&r.path, "afile.txt", "x");
        let entries = list_dir(r.path.clone()).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"zdir") && names.contains(&"afile.txt"));
        let first_file = entries.iter().position(|e| !e.is_directory).unwrap();
        let dirs_before = entries[..first_file].iter().all(|e| e.is_directory);
        assert!(dirs_before, "dirs should precede files: {names:?}");
    }

    #[test]
    fn list_branches_and_parents() {
        let r = init_repo();
        // main → feature/a (1 commit) → feature/b (1 commit)
        run_git(&r.path, &["switch", "-c", "feature/a"]);
        commit_file(&r.path, "a.txt", "a", "a1");
        run_git(&r.path, &["switch", "-c", "feature/b"]);
        commit_file(&r.path, "b.txt", "b", "b1");
        run_git(&r.path, &["switch", "main"]);

        let bs = list_branches_sync(r.path.clone()).unwrap();
        let by = |n: &str| bs.iter().find(|b| b.name == n).unwrap();
        assert_eq!(bs.len(), 3);
        assert_eq!(by("feature/a").kind, "WIP");
        assert_eq!(by("main").parent, None);
        assert_eq!(by("feature/a").parent.as_deref(), Some("main"));
        assert_eq!(by("feature/b").parent.as_deref(), Some("feature/a"));
    }

    #[test]
    fn read_head_file_returns_committed_then_empty_for_untracked() {
        let r = init_repo();
        commit_file(&r.path, "f.txt", "committed\n", "c");
        put_file(&r.path, "f.txt", "working changes\n"); // dirty
        let head =
            read_head_file(Path::new(&r.path).join("f.txt").to_string_lossy().into()).unwrap();
        assert_eq!(head, "committed\n");
        // untracked file → empty HEAD
        put_file(&r.path, "new.txt", "x");
        let none =
            read_head_file(Path::new(&r.path).join("new.txt").to_string_lossy().into()).unwrap();
        assert_eq!(none, "");
    }

    #[test]
    fn create_and_remove_worktree() {
        let r = init_repo();
        let wt = create_worktree(r.path.clone(), "feature/wt".into()).unwrap();
        assert!(Path::new(&wt).exists(), "worktree dir exists");
        // listed by git
        let list = Command::new("git")
            .args(["-C", &r.path, "worktree", "list"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&list.stdout).contains(&wt));
        remove_worktree(wt.clone()).unwrap();
        assert!(!Path::new(&wt).exists(), "worktree dir removed");
    }

    #[test]
    fn worktree_refusals_say_why() {
        let r = init_repo();
        let head = String::from_utf8_lossy(&Command::new("git").args(["-C", &r.path, "branch", "--show-current"]).output().unwrap().stdout).trim().to_string();
        let e = create_worktree(r.path.clone(), head).unwrap_err();
        assert!(e.contains("already checked out") || e.contains("already used by worktree"), "{e}");
        let wt = create_worktree(r.path.clone(), "feature/twice".into()).unwrap();
        let e = create_worktree(r.path.clone(), "feature/twice".into()).unwrap_err();
        assert!(e.contains("already exists") || e.contains("already checked out") || e.contains("already used by worktree"), "{e}");
        remove_worktree(wt).unwrap();
    }

    #[test]
    fn create_file_makes_empty_then_preserves_existing() {
        let r = init_repo();
        let f = Path::new(&r.path)
            .join("sub/new.txt")
            .to_string_lossy()
            .into_owned();
        create_file(f.clone()).unwrap();
        assert!(Path::new(&f).exists(), "new file created");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "");
        // Re-creating over an existing file must NOT truncate it.
        std::fs::write(&f, "keep").unwrap();
        create_file(f.clone()).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "keep");
    }

    #[test]
    fn branch_detail_reports_commits_and_diff() {
        let r = init_repo();
        run_git(&r.path, &["switch", "-c", "feature/x"]);
        commit_file(&r.path, "x.txt", "x", "add x");
        run_git(&r.path, &["switch", "main"]);

        let d = branch_detail(r.path.clone(), "feature/x".into()).unwrap();
        assert_eq!(d.base, "main");
        assert_eq!(d.ahead, 1);
        assert_eq!(d.behind, 0);
        assert_eq!(d.commits.len(), 1);
        assert_eq!(d.commits[0].subject, "add x");
        assert!(d.changed_files.contains(&"x.txt".to_string()));
    }

    #[test]
    fn branch_detail_base_branch_has_nothing_ahead_and_errors_on_unknown() {
        let r = init_repo();
        commit_file(&r.path, "a.txt", "a", "c1");
        commit_file(&r.path, "b.txt", "b", "c2");
        // Inspecting main itself (no base above it) must not report its whole history
        // as "ahead".
        let d = branch_detail(r.path.clone(), "main".into()).unwrap();
        assert_eq!(d.base, "");
        assert_eq!(d.ahead, 0);
        assert_eq!(d.behind, 0);
        assert!(d.changed_files.is_empty());
        // Unknown branch → explicit error, not a silently empty card.
        assert!(branch_detail(r.path.clone(), "does-not-exist".into()).is_err());
    }
}

// ─── PRD document scanner ───────────────────────────────────────────────────

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrdDoc {
    pub name: String,
    pub slug: String,
    pub prd_path: String,
    pub progress_path: Option<String>,
    pub status: String,
    pub owner: Option<String>,
    pub started: Option<String>,
    pub completed: Option<String>,
    pub total_phases: u32,
    pub done_phases: u32,
    pub phase_summary: Vec<String>,
}

fn parse_frontmatter_field(content: &str, key: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "---" && !content.starts_with(trimmed) {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix(&format!("{key}:")) {
            let val = rest.trim().trim_matches('"').trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn extract_status_from_prd(content: &str) -> String {
    for line in content.lines() {
        let lower = line.to_lowercase();
        if lower.contains("**status:**") || lower.contains("status:") {
            let cleaned = line
                .replace("**Status:**", "")
                .replace("**status:**", "")
                .replace("status:", "")
                .trim()
                .to_string();
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
    }
    "unknown".to_string()
}

fn count_phases(content: &str) -> (u32, u32, Vec<String>) {
    let mut total = 0u32;
    let mut done = 0u32;
    let mut summaries = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if (trimmed.starts_with("### Faz ") || trimmed.starts_with("### Phase "))
            && !trimmed.contains("Çıktı")
        {
            total += 1;
            let is_done =
                trimmed.contains("✅") || trimmed.contains("done") || trimmed.contains("PASS");
            if is_done {
                done += 1;
            }
            summaries.push(trimmed.trim_start_matches('#').trim().to_string());
        }
    }
    (total, done, summaries)
}

pub fn scan_prd_docs(dirs: Vec<String>) -> Vec<PrdDoc> {
    let mut results = Vec::new();
    for dir in &dirs {
        let docs_dir = Path::new(dir).join("docs");
        if !docs_dir.is_dir() {
            continue;
        }
        let entries = match std::fs::read_dir(&docs_dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let mut prd_files: Vec<String> = Vec::new();
        let mut progress_files: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("prd-") && name.ends_with(".progress.md") {
                let slug = name
                    .strip_prefix("prd-")
                    .unwrap_or(&name)
                    .strip_suffix(".progress.md")
                    .unwrap_or(&name)
                    .to_string();
                progress_files.insert(slug, entry.path().to_string_lossy().to_string());
            } else if name.starts_with("prd-") && name.ends_with(".md") {
                prd_files.push(entry.path().to_string_lossy().to_string());
            }
        }

        for prd_path in prd_files {
            let file_name = Path::new(&prd_path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let slug = file_name
                .strip_prefix("prd-")
                .unwrap_or(&file_name)
                .strip_suffix(".md")
                .unwrap_or(&file_name)
                .to_string();

            let prd_content = std::fs::read_to_string(&prd_path).unwrap_or_default();

            let title = prd_content
                .lines()
                .find(|l| l.starts_with("# "))
                .map(|l| l.trim_start_matches('#').trim().to_string())
                .unwrap_or_else(|| slug.replace('-', " "));

            let progress_path = progress_files.get(&slug).cloned();

            let (status, started, completed, total_phases, done_phases, phase_summary) =
                if let Some(pp) = &progress_path {
                    let prog_content = std::fs::read_to_string(pp).unwrap_or_default();
                    let st = parse_frontmatter_field(&prog_content, "status")
                        .unwrap_or_else(|| "draft".to_string());
                    let started = parse_frontmatter_field(&prog_content, "started");
                    let completed = parse_frontmatter_field(&prog_content, "completed");
                    let (total, done, sums) = count_phases(&prog_content);
                    (st, started, completed, total, done, sums)
                } else {
                    let st = extract_status_from_prd(&prd_content);
                    (st, None, None, 0, 0, Vec::new())
                };

            let owner = prd_content
                .lines()
                .find(|l| l.to_lowercase().contains("**owner:**"))
                .map(|l| {
                    l.replace("**Owner:**", "")
                        .replace("**owner:**", "")
                        .trim()
                        .to_string()
                });

            results.push(PrdDoc {
                name: title,
                slug,
                prd_path,
                progress_path,
                status,
                owner,
                started,
                completed,
                total_phases,
                done_phases,
                phase_summary,
            });
        }
    }
    // Dedup by slug: with multiple roots scanned (a repo + its worktrees share
    // committed docs), the SAME PRD can appear more than once. Keep the richest copy
    // — one WITH a progress file, else the most-advanced (more done phases).
    let mut by_slug: std::collections::HashMap<String, PrdDoc> = std::collections::HashMap::new();
    for doc in results {
        let replace = match by_slug.get(&doc.slug) {
            None => true,
            Some(cur) => {
                (doc.progress_path.is_some() && cur.progress_path.is_none())
                    || doc.done_phases > cur.done_phases
            }
        };
        if replace {
            by_slug.insert(doc.slug.clone(), doc);
        }
    }
    let mut results: Vec<PrdDoc> = by_slug.into_values().collect();
    results.sort_by(|a, b| a.name.cmp(&b.name));
    results
}

#[cfg(test)]
mod path_kind_tests {
    use super::*;

    #[test]
    fn resolve_path_kind_classifies() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        // absolute dir
        assert_eq!(
            resolve_path_kind(d.to_string_lossy().into(), None).kind,
            "dir"
        );
        // absolute file
        let f = d.join("a.txt");
        std::fs::write(&f, "x").unwrap();
        let r = resolve_path_kind(f.to_string_lossy().into(), None);
        assert_eq!(r.kind, "file");
        assert_eq!(r.resolved, f.to_string_lossy());
        // relative joined to cwd
        let rel = resolve_path_kind("a.txt".into(), Some(d.to_string_lossy().into()));
        assert_eq!(rel.kind, "file");
        assert_eq!(rel.resolved, f.to_string_lossy());
        // non-existent
        assert_eq!(
            resolve_path_kind("/no/such/path/xyz".into(), None).kind,
            "none"
        );
        // trailing token that isn't a path
        assert_eq!(resolve_path_kind("not-a-path".into(), None).kind, "none");
    }

    #[test]
    fn resolve_path_kind_expands_tilde() {
        // ~ expands to $HOME which exists as a dir.
        if std::env::var("HOME").is_ok() {
            assert_eq!(resolve_path_kind("~".into(), None).kind, "dir");
        }
    }

    #[test]
    fn a_mac_without_git_still_gets_the_tools() {
        let m = claude_install_report(true, Err("git not found".into())).unwrap();
        assert!(m.starts_with("Muya's tools are connected to Claude.") && m.ends_with("git not found"), "{m}");
        assert_eq!(claude_install_report(false, Err("git not found".into())), Err("git not found".into()));
    }

    // ----- install_muya_plugin: idempotency decision -----

    #[test]
    fn idempotent_success_when_exit_ok() {
        assert!(is_idempotent_success(true, "installed", ""));
    }

    #[test]
    fn idempotent_success_when_already_added() {
        assert!(is_idempotent_success(
            false,
            "",
            "Error: marketplace 'muya' already exists"
        ));
        assert!(is_idempotent_success(
            false,
            "plugin muya-mcp is already installed",
            ""
        ));
    }

    #[test]
    fn not_idempotent_success_on_a_real_failure() {
        assert!(!is_idempotent_success(
            false,
            "",
            "Error: repository not found"
        ));
        assert!(!is_idempotent_success(false, "", ""));
    }
}

/// Raw bytes of a viewable file (the Tauri command wraps them in an IPC response).
pub fn read_file_bytes(path: String) -> Result<Vec<u8>, String> {
    read_view_bytes(Path::new(&path), MAX_VIEW_BYTES)
}

/// The part of `relaunch_in_place` before the app exits: start the detached relauncher.
pub fn spawn_relauncher() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| format!("current_exe: {e}"))?;
    let bundle = bundle_root_from_exe(&exe).ok_or("not running from an app bundle")?;
    let original = crate::app_location::original_bundle(Path::new(&bundle))
        .ok_or("macOS did not say where the original app is")?;
    if crate::app_location::has_quarantine(&original) {
        return Err(
            "the original app is still quarantined — relaunching would translocate it again".into(),
        );
    }
    Command::new("/bin/sh")
        .args([
            "-c",
            RELAUNCH_SCRIPT,
            "muya-relaunch",
            &std::process::id().to_string(),
        ])
        .arg(&original)
        .arg("/usr/bin/open")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn relauncher: {e}"))?;
    Ok(())
}
