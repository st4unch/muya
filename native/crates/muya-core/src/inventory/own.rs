//! Muya's own guides, served like installed skills, so that every client can learn Muya's tools without an install. They are built
//! into the program; a copy on disk lets the same code read them that reads installed ones.

use super::model::{Item, Snapshot};
use std::path::{Path, PathBuf};

/// The provider name of these skills.
pub const TOOL: &str = "muya";
const AGENTS: &str = "muya-agents";
const GUIDES: [(&str, &str); 2] = [
    (AGENTS, include_str!("../../../../../claude-plugin/muya-mcp/skills/muya-agents/SKILL.md")),
    ("muya-mcp", include_str!("../../../../../claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md")),
];

pub fn folder() -> Result<PathBuf, String> {
    Ok(dirs_next::data_local_dir().ok_or("There is no folder for app data.")?.join("muya/skills"))
}

/// The snapshot with Muya's guides, whose copies are kept right in `folder`. `guest`: for a background agent, which cannot start agents.
pub fn added(s: &Snapshot, folder: &Path, guest: bool) -> Result<Snapshot, String> {
    let mut out = s.clone();
    for (name, text) in GUIDES.iter().filter(|(n, _)| !(guest && *n == AGENTS)) {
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
