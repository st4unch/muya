//! Bounded directory walks (PRD §2.4) and the project-link containment of D29.

use super::read::Ctx;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const MAX_DEPTH: usize = 4;
pub const MAX_ENTRIES: usize = 2000;

pub fn dev_ino(p: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// (mtime ns, size, inode) of a path, `missing` when it does not exist. Links are followed.
pub fn stat_sig(p: &Path) -> String {
    match std::fs::metadata(p) {
        Ok(m) => format!("{}.{}:{}:{}", m.mtime(), m.mtime_nsec(), m.len(), m.ino()),
        Err(_) => "missing".to_string(),
    }
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
}

/// Directory entries sorted by name; at most 2000, one `walk-truncated` warning beyond that.
pub fn list_dir(dir: &Path, ctx: &mut Ctx) -> Vec<Entry> {
    ctx.touch(dir);
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = Vec::new();
    for e in rd.flatten() {
        if out.len() >= MAX_ENTRIES {
            ctx.warn("walk-truncated", dir);
            break;
        }
        out.push(Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// How a container's entries are read: freely (user, managed, plugin) or contained (project).
#[derive(Clone)]
pub enum Mode {
    Free,
    Contained {
        /// Canonical container path the files must stay below.
        container: PathBuf,
        /// The container itself leads outside its owner: every row is flagged.
        escaped: bool,
    },
}

impl Mode {
    fn inside(&self, canon: &Path) -> bool {
        match self {
            Mode::Free => true,
            Mode::Contained { container, escaped } => !escaped && canon.starts_with(container),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MdFound {
    pub subdirs: Vec<String>,
    pub stem: String,
    /// Canonical path for a contained row that passed; the listed path otherwise.
    pub path: PathBuf,
    pub escaped: bool,
}

/// All `*.md` files below a container (depth 4, 2000 entries per directory, links once).
pub fn walk_md(container: &Path, mode: &Mode, ctx: &mut Ctx) -> Vec<MdFound> {
    let mut seen = HashSet::new();
    if let Some(id) = dev_ino(container) {
        seen.insert(id);
    }
    let mut out = Vec::new();
    walk_md_in(container, mode, &mut Vec::new(), &mut seen, ctx, &mut out);
    out
}

fn walk_md_in(
    dir: &Path,
    mode: &Mode,
    subdirs: &mut Vec<String>,
    seen: &mut HashSet<(u64, u64)>,
    ctx: &mut Ctx,
    out: &mut Vec<MdFound>,
) {
    for entry in list_dir(dir, ctx) {
        let link = is_link(&entry.path);
        let Ok(meta) = std::fs::metadata(&entry.path) else {
            continue;
        };
        if meta.is_dir() {
            if matches!(mode, Mode::Contained { .. }) && link {
                let canon = std::fs::canonicalize(&entry.path).unwrap_or_default();
                if !mode.inside(&canon) {
                    ctx.warn("path-escape", &entry.path);
                    continue;
                }
            }
            if subdirs.len() >= MAX_DEPTH {
                ctx.warn("walk-truncated", dir);
                continue;
            }
            if !seen.insert((meta.dev(), meta.ino())) {
                if link {
                    ctx.warn("walk-truncated", dir);
                }
                continue;
            }
            subdirs.push(entry.name.clone());
            walk_md_in(&entry.path, mode, subdirs, seen, ctx, out);
            subdirs.pop();
        } else if meta.is_file() {
            let Some(stem) = entry
                .name
                .strip_suffix(".md")
                .or_else(|| entry.name.strip_suffix(".MD"))
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let (path, escaped) = match mode {
                Mode::Free => (entry.path.clone(), false),
                Mode::Contained { .. } => {
                    let canon = std::fs::canonicalize(&entry.path).unwrap_or_default();
                    if mode.inside(&canon) {
                        (canon, false)
                    } else {
                        (entry.path.clone(), true)
                    }
                }
            };
            out.push(MdFound {
                subdirs: subdirs.clone(),
                stem: stem.to_string(),
                path,
                escaped,
            });
        }
    }
}

#[derive(Debug, Clone)]
pub struct SkillFound {
    pub name: String,
    pub dir: PathBuf,
    /// The skill file, when the row is not flagged.
    pub file: Option<PathBuf>,
    pub case_diag: bool,
    pub escaped: bool,
    pub skills_dir_plugin: bool,
}

/// Folders directly inside a skills container that hold a skill file (PRD D17, D29).
pub fn list_skills(container: &Path, mode: &Mode, ctx: &mut Ctx) -> Vec<SkillFound> {
    let mut out = Vec::new();
    for entry in list_dir(container, ctx) {
        let Ok(meta) = std::fs::metadata(&entry.path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let flagged = |name: &str, dir: &Path| SkillFound {
            name: name.to_string(),
            dir: dir.to_path_buf(),
            file: None,
            case_diag: false,
            escaped: true,
            skills_dir_plugin: false,
        };
        if let Mode::Contained { escaped, .. } = mode {
            let canon = std::fs::canonicalize(&entry.path).unwrap_or_default();
            if *escaped || (is_link(&entry.path) && !mode.inside(&canon)) {
                out.push(flagged(&entry.name, &entry.path));
                continue;
            }
        }
        let plugin_manifest = entry.path.join(".claude-plugin").join("plugin.json");
        ctx.touch(&plugin_manifest);
        let is_plugin = plugin_manifest.is_file();
        let inner = list_dir(&entry.path, ctx);
        let found = inner
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("SKILL.md"));
        let Some(file_entry) = found else {
            if is_plugin {
                ctx.warn("skills-dir-plugin-not-scanned", &entry.path);
            }
            continue;
        };
        if is_plugin {
            ctx.warn("skills-dir-plugin-not-scanned", &entry.path);
        }
        if !std::fs::metadata(&file_entry.path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let case_diag = file_entry.name != "SKILL.md";
        let (file, escaped) = match mode {
            Mode::Free => (file_entry.path.clone(), false),
            Mode::Contained { .. } => {
                let canon = std::fs::canonicalize(&file_entry.path).unwrap_or_default();
                if mode.inside(&canon) {
                    (canon, false)
                } else {
                    (PathBuf::new(), true)
                }
            }
        };
        out.push(SkillFound {
            name: entry.name.clone(),
            dir: entry.path.clone(),
            file: (!escaped).then_some(file),
            case_diag,
            escaped,
            skills_dir_plugin: is_plugin,
        });
    }
    out
}

/// Canonical form of a project container and whether it leaves its owner (PRD D29, rule 1).
pub fn project_container(owner_canon: &Path, container: &Path, ctx: &mut Ctx) -> Option<Mode> {
    ctx.touch(container);
    if !container.is_dir() {
        return None;
    }
    let canon = std::fs::canonicalize(container).ok()?;
    Some(Mode::Contained {
        escaped: !canon.starts_with(owner_canon),
        container: canon,
    })
}

/// Folders above `root_canon`, up to and including the nearest one with a `.git` entry.
/// Empty when the root itself holds `.git` or no such folder exists within 32 levels.
pub fn parents_to_repo(root_canon: &Path, ctx: &mut Ctx) -> Vec<PathBuf> {
    let mut chain = Vec::new();
    let mut cur = root_canon.to_path_buf();
    for _ in 0..=32 {
        let git = cur.join(".git");
        ctx.touch(&git);
        if std::fs::symlink_metadata(&git).is_ok() {
            return if cur == root_canon { Vec::new() } else { chain };
        }
        let Some(parent) = cur.parent().map(Path::to_path_buf) else {
            return Vec::new();
        };
        chain.push(parent.clone());
        cur = parent;
    }
    Vec::new()
}
