//! Muya's own guides, served like installed skills, so that every client can learn Muya's tools without an install. They are built
//! into the program; a copy on disk lets the same code read them that reads installed ones.

use super::model::{Item, Snapshot};
use std::path::{Path, PathBuf};

/// The provider name of these skills.
pub const TOOL: &str = "muya";
const AGENTS: &str = "muya-agents";
const MCP: &str = "muya-mcp";
const MCP_GUIDE: &str = include_str!("../../../../../claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md");
static EXTENDED_GUIDE: std::sync::OnceLock<fn(&str) -> String> = std::sync::OnceLock::new();

/// Register a function at startup to extend the built-in MCP guide each time it is served.
pub fn extend_mcp_guide(extend: fn(&str) -> String) {
    assert!(EXTENDED_GUIDE.set(extend).is_ok(), "MCP guide already extended");
}

/// A guide of a companion build: its name, and its text while it is available.
pub type Guide = (&'static str, fn() -> Option<&'static str>);
static ADDED_GUIDE: std::sync::OnceLock<Guide> = std::sync::OnceLock::new();

/// Register one more guide at startup. Whether it is available is asked each time.
pub fn add_guide(guide: Guide) {
    assert!(ADDED_GUIDE.set(guide).is_ok(), "guide already added");
}

pub fn folder() -> Result<PathBuf, String> {
    Ok(dirs_next::data_local_dir().ok_or("There is no folder for app data.")?.join("muya/skills"))
}

/// The snapshot with Muya's guides, whose copies are kept right in `folder`. `guest`: for a background agent, which cannot start agents.
pub fn added(s: &Snapshot, folder: &Path, guest: bool) -> Result<Snapshot, String> {
    let mut out = s.clone();
    let extended = EXTENDED_GUIDE.get().map(|extend| extend(MCP_GUIDE));
    let guides = [
        (AGENTS, include_str!("../../../../../claude-plugin/muya-mcp/skills/muya-agents/SKILL.md")),
        (MCP, extended.as_deref().unwrap_or(MCP_GUIDE)),
    ];
    let added = ADDED_GUIDE.get().and_then(|(name, text)| Some((*name, text()?)));
    for (name, text) in guides.into_iter().chain(added).filter(|(n, _)| !(guest && *n == AGENTS)) {
        let dir = folder.join(name);
        let file = dir.join("SKILL.md");
        if std::fs::read(&file).ok().as_deref() != Some(text.as_bytes()) {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            crate::fsutil::atomic_write(&file, text.as_bytes())?;
        }
        let description = super::skills::frontmatter(text).and_then(|h| Some(h.get("description")?.as_str()?.to_string())).unwrap_or_default();
        out.items.push(Item {
            id: format!("{TOOL}:skill:{name}"),
            tool: TOOL.into(),
            kind: "skill".into(),
            name: name.to_string(),
            origin: "builtin".into(),
            state: "active".into(),
            file: file.display().to_string(),
            description,
            ..Default::default()
        });
    }
    Ok(out)
}
