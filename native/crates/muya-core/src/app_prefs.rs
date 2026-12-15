//! App-wide preferences the Rust side needs before the UI loads, kept in
//! `~/.claude/muya-app.json` (docs/prd-schedules-background.md).
//!
//! Its own file: `debuglog.rs` rewrites `muya-settings.json` whole, so a key put
//! there would be lost on the next debug-log change.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use std::sync::Mutex;

pub use muya_tool_catalog::{ReplyFormat, SearchModel};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppPrefs {
    /// The red close button hides the window and Muya keeps running (sessions and
    /// schedules stay alive). Off: closing the window quits, as before 4.1.2.
    #[serde(default = "yes")]
    pub keep_running_in_background: bool,
    /// Claude's status data (model, context, cost) in Muya's footer, through a
    /// `statusLine` in `~/.claude/settings.json` (docs/prd-statusline-user-settings.md).
    #[serde(default = "yes")]
    pub claude_status_in_footer: bool,
    /// Which tools the MCP sidecar lists (docs/prd-mcp-gateway.md D8): `"full"` or `"compact"`. A plain
    /// string, read leniently (D38): a value that is not a string counts as `"full"` and does not fail the
    /// parse, so a slip in this hand-edited field cannot reset the two preferences above.
    #[serde(default = "full", deserialize_with = "lenient_mode")]
    pub mcp_tool_mode: String,
    #[serde(default, deserialize_with = "lenient_search_model", skip_serializing_if = "Option::is_none")]
    pub mcp_search_model: Option<SearchModel>,
    #[serde(default, deserialize_with = "lenient_reply_format")]
    pub mcp_reply_format: ReplyFormat,
}

fn lenient_reply_format<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ReplyFormat, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(value.as_str().and_then(ReplyFormat::parse).unwrap_or_default())
}

fn lenient_search_model<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<SearchModel>, D::Error> {
    Ok(SearchModel::from_value(serde_json::Value::deserialize(d)?))
}

fn full() -> String {
    "full".to_string()
}

fn lenient_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => s,
        _ => full(),
    })
}

fn yes() -> bool {
    true
}

impl Default for AppPrefs {
    fn default() -> Self {
        AppPrefs {
            keep_running_in_background: true,
            claude_status_in_footer: true,
            mcp_tool_mode: full(),
            mcp_search_model: None,
            mcp_reply_format: ReplyFormat::default(),
        }
    }
}

/// Read once at startup and on every change, so the close handler never touches disk.
static KEEP_RUNNING: AtomicBool = AtomicBool::new(true);

fn path_under(home: &Path) -> PathBuf {
    home.join(".claude").join("muya-app.json")
}

fn prefs_path() -> Option<PathBuf> {
    dirs_next::home_dir().map(|h| path_under(&h))
}

fn read_at(path: &Path) -> AppPrefs {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_at(path: &Path, prefs: &AppPrefs) -> Result<(), String> {
    let dir = path.parent().ok_or("bad path")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(prefs).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// The footer-status switch, read straight from disk (startup only).
pub fn claude_status_in_footer() -> bool {
    prefs_path().map(|p| read_at(&p)).unwrap_or_default().claude_status_in_footer
}

/// Apply the saved preferences. Called once from setup.
pub fn load() {
    let prefs = prefs_path().map(|p| read_at(&p)).unwrap_or_default();
    KEEP_RUNNING.store(prefs.keep_running_in_background, Ordering::Relaxed);
}

/// Test seam used by the app's own tests (cfg(test) does not cross crates).
pub fn set_keep_running_for_test(on: bool) {
    KEEP_RUNNING.store(on, Ordering::Relaxed);
}

pub fn keep_running_in_background() -> bool {
    KEEP_RUNNING.load(Ordering::Relaxed)
}

pub fn app_prefs_get() -> AppPrefs {
    prefs_path().map(|p| read_at(&p)).unwrap_or_default()
}

/// A file that exists but does not parse is about to be rewritten from defaults: keep its bytes beside it so a
/// typing slip in one key does not silently cost the others (docs/prd-mcp-gateway-card.md D20). Best effort.
fn backup_unparsable(path: &Path) {
    if let Ok(bytes) = std::fs::read(path) {
        if serde_json::from_slice::<AppPrefs>(&bytes).is_err() {
            // Replace whatever is there (a planted symlink included) rather than write through it.
            let bak = path.with_extension("json.bak");
            let _ = std::fs::remove_file(&bak);
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&bak) {
                let _ = f.write_all(&bytes);
            }
        }
    }
}

pub fn app_prefs_update(update: impl FnOnce(&mut AppPrefs) -> Result<(), String>) -> Result<(), String> {
    static WRITE_LOCK: Mutex<()> = Mutex::new(());
    let _guard = WRITE_LOCK.lock().map_err(|_| "App preferences are unavailable.")?;
    let path = prefs_path().ok_or("No home folder.")?;
    let mut prefs = read_at(&path);
    let previous_footer = prefs.claude_status_in_footer;
    update(&mut prefs)?;
    // The footer switch edits ~/.claude/settings.json first: when that fails nothing is
    // saved, so trying again really tries again.
    if previous_footer != prefs.claude_status_in_footer {
        crate::statusline::apply(prefs.claude_status_in_footer)?;
    }
    backup_unparsable(&path);
    write_at(&path, &prefs)?;
    KEEP_RUNNING.store(prefs.keep_running_in_background, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_old_file_keeps_running_and_a_save_round_trips() {
        let home = std::env::temp_dir().join(format!("muya-prefs-{}", std::process::id()));
        let path = path_under(&home);
        assert!(read_at(&path).keep_running_in_background, "no file → on");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}").unwrap();
        assert!(
            read_at(&path).keep_running_in_background,
            "unknown keys → on"
        );
        let off = AppPrefs {
            keep_running_in_background: false,
            claude_status_in_footer: false,
            ..AppPrefs::default()
        };
        write_at(&path, &off).unwrap();
        assert_eq!(read_at(&path), off);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn search_model_is_lenient_and_preserves_other_preferences() {
        for model in [
            serde_json::Value::Null,
            serde_json::json!(false),
            serde_json::json!({"cli": "unknown", "model": "example"}),
            serde_json::json!({"cli": "claude", "model": "  "}),
            serde_json::json!({"cli": "codex", "model": "example", "mode": "other"}),
            serde_json::json!({"cli": "codex", "model": "example", "effort": []}),
        ] {
            let prefs: AppPrefs = serde_json::from_value(serde_json::json!({
                "keepRunningInBackground": false, "mcpToolMode": "compact", "mcpSearchModel": model
            })).unwrap();
            assert!(prefs.mcp_search_model.is_none());
            assert!(!prefs.keep_running_in_background);
            assert_eq!(prefs.mcp_tool_mode, "compact");
        }
        assert!(AppPrefs::default().mcp_search_model.is_none());
        let prefs: AppPrefs = serde_json::from_str(r#"{"mcpSearchModel":{"cli":"claude","model":"haiku"}}"#).unwrap();
        assert_eq!(serde_json::to_value(prefs).unwrap()["mcpSearchModel"], serde_json::json!({
            "cli": "claude", "model": "haiku", "effort": "low", "mode": "weak",
        }));
    }

    #[test]
    fn mcp_tool_mode_defaults_to_full_and_is_read_leniently() {
        let at = |json: &str| {
            let home = std::env::temp_dir().join(format!("muya-prefs-mode-{}-{}", std::process::id(), json.len()));
            let path = path_under(&home);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, json).unwrap();
            let p = read_at(&path);
            let _ = std::fs::remove_dir_all(&home);
            p
        };
        assert_eq!(serde_json::from_str::<AppPrefs>("{}").unwrap().mcp_tool_mode, "full");
        let p = at(r#"{"keepRunningInBackground":false,"mcpToolMode":"x"}"#);
        assert_eq!((p.keep_running_in_background, p.mcp_tool_mode.as_str()), (false, "x"));
        let p = at(r#"{"keepRunningInBackground":false,"mcpToolMode":5}"#);
        assert_eq!((p.keep_running_in_background, p.mcp_tool_mode.as_str()), (false, "full"));
        assert_eq!(at(r#"{"mcpToolMode":"compact"}"#).mcp_tool_mode, "compact");
        assert_eq!(serde_json::to_value(AppPrefs::default()).unwrap()["mcpToolMode"], "full");
    }
}
