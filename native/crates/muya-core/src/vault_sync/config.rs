//! Sync settings of this device: on/off, mode, network, retention, label and the bound vault folder (PRD §6.5, D15).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Realtime,
    /// Minutes: 5, 10, 25 or 60.
    Interval(u16),
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Network {
    Any,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    pub enabled: bool,
    pub mode: Mode,
    pub network: Option<Network>,
    /// Announce this device and look for members on the local network (mDNS); only used in `Network::Local`.
    pub lan_discovery: bool,
    pub retention_days: Option<u32>,
    pub device_label: String,
    pub vault_id: String,
    pub vault_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultBinding {
    Same,
    Changed,
    Missing,
}

fn new_vault_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

impl Default for SyncConfig {
    fn default() -> Self {
        SyncConfig {
            enabled: false,
            mode: Mode::Realtime,
            network: None,
            lan_discovery: false,
            retention_days: Some(30),
            device_label: default_device_label(),
            vault_id: String::new(),
            vault_path: None,
        }
    }
}

impl SyncConfig {
    /// A missing, unreadable or invalid file means sync is off: nothing may start from a half-trusted config.
    /// Invalid fields fall back to defaults; valid ones are kept.
    pub fn load(dir: &Path) -> SyncConfig {
        let Some(mut c) = std::fs::read(dir.join("config.json")).ok().and_then(|b| serde_json::from_slice::<SyncConfig>(&b).ok()) else {
            return SyncConfig::default();
        };
        if c.validate().is_err() {
            let defaults = SyncConfig::default();
            c.enabled = false;
            if !matches!(c.mode, Mode::Realtime | Mode::Manual | Mode::Interval(5 | 10 | 25 | 60)) {
                c.mode = defaults.mode;
            }
            if !matches!(c.retention_days, None | Some(7 | 30 | 90)) {
                c.retention_days = defaults.retention_days;
            }
        }
        c
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("config.json");
        let tmp = dir.join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.enabled && self.network.is_none() {
            return Err("choose a network mode (Any network or Local network only) before switching sync on".into());
        }
        if let Mode::Interval(n) = self.mode {
            if ![5, 10, 25, 60].contains(&n) {
                return Err(format!("sync interval must be 5, 10, 25 or 60 minutes, not {n}"));
            }
        }
        if !matches!(self.retention_days, None | Some(7 | 30 | 90)) {
            return Err("retention must be 7, 30 or 90 days, or kept forever".into());
        }
        Ok(())
    }

    /// Compares the folder notes use now with the one this config was bound to. Any difference, including a
    /// first bind or an empty id, gets a new `vault_id`: the caller then clears every `base-*` file so an old base never meets a new folder.
    pub fn bind_vault(&mut self, current: Option<&str>) -> VaultBinding {
        match current {
            None => VaultBinding::Missing,
            Some(p) if self.vault_path.as_deref() == Some(p) && !self.vault_id.is_empty() => VaultBinding::Same,
            Some(p) => {
                self.vault_path = Some(p.to_string());
                self.vault_id = new_vault_id();
                VaultBinding::Changed
            }
        }
    }
}

/// Same character set as `conflict_name`'s device part, so a label is safe inside a file name.
fn sanitise_label(raw: &str) -> String {
    let host = match raw.len().checked_sub(6) {
        Some(at) if raw.is_char_boundary(at) && raw[at..].eq_ignore_ascii_case(".local") => &raw[..at],
        _ => raw,
    };
    let label: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-' { c } else { '_' })
        .take(32)
        .collect();
    if label.trim().is_empty() {
        "Mac".to_string()
    } else {
        label
    }
}

pub fn default_device_label() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for the length given; its last byte is never written, so it stays NUL.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
    let name = if ok {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        String::new()
    };
    sanitise_label(&name)
}

pub fn vault_sync_dir() -> PathBuf {
    dirs_next::home_dir().unwrap_or_default().join(".claude").join("muya-vault-sync")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> SyncConfig {
        SyncConfig { enabled: true, network: Some(Network::Local), ..SyncConfig::default() }
    }

    #[test]
    fn defaults_are_off() {
        let c = SyncConfig::default();
        assert!(!c.enabled);
        assert_eq!(c.mode, Mode::Realtime);
        assert_eq!(c.network, None);
        assert_eq!(c.retention_days, Some(30));
        assert!(!c.device_label.is_empty());
        assert_eq!(c.vault_id, "", "an id is made only when a folder is bound");
        assert_eq!(c.vault_path, None);
        assert!(c.validate().is_ok(), "off is always valid");
    }

    #[test]
    fn lan_discovery_is_off_by_default_and_a_file_without_the_field_loads_off() {
        assert!(!SyncConfig::default().lan_discovery);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), br#"{"enabled":true,"network":"Local","mode":"Manual"}"#).unwrap();
        let c = SyncConfig::load(dir.path());
        assert!(c.enabled && !c.lan_discovery);
        let on = SyncConfig { lan_discovery: true, ..c };
        on.save(dir.path()).unwrap();
        assert!(SyncConfig::load(dir.path()).lan_discovery, "the switch survives a save and a load");
    }

    #[test]
    fn enable_without_network_is_rejected() {
        let c = SyncConfig { enabled: true, ..SyncConfig::default() };
        assert!(c.validate().unwrap_err().contains("network"));
        assert!(on().validate().is_ok());
    }

    #[test]
    fn bad_interval_rejected() {
        for n in [0u16, 1, 4, 6, 24, 61, 120] {
            assert!(SyncConfig { mode: Mode::Interval(n), ..on() }.validate().is_err(), "{n}");
        }
        for n in [5u16, 10, 25, 60] {
            assert!(SyncConfig { mode: Mode::Interval(n), ..on() }.validate().is_ok(), "{n}");
        }
    }

    #[test]
    fn bad_retention_rejected() {
        for d in [Some(0u32), Some(1), Some(31), Some(365)] {
            assert!(SyncConfig { retention_days: d, ..on() }.validate().is_err(), "{d:?}");
        }
        for d in [None, Some(7), Some(30), Some(90)] {
            assert!(SyncConfig { retention_days: d, ..on() }.validate().is_ok(), "{d:?}");
        }
    }

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let c = SyncConfig {
            mode: Mode::Interval(25),
            retention_days: None,
            device_label: "Desk".into(),
            vault_path: Some("/v".into()),
            ..on()
        };
        c.save(dir.path()).unwrap();
        assert_eq!(SyncConfig::load(dir.path()), c);
        assert!(!dir.path().join("config.json.tmp").exists());
    }

    #[test]
    fn corrupt_file_falls_back_to_off() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), b"{ not json").unwrap();
        let c = SyncConfig::load(dir.path());
        assert!(!c.enabled);
        assert_eq!(c.mode, Mode::Realtime);
        let missing = tempfile::tempdir().unwrap();
        assert!(!SyncConfig::load(&missing.path().join("none")).enabled);
    }

    #[test]
    fn bind_vault_changed_rotates_id() {
        let mut c = SyncConfig { vault_path: Some("/old".into()), vault_id: "a".repeat(32), ..on() };
        let id = c.vault_id.clone();
        assert_eq!(c.bind_vault(Some("/old")), VaultBinding::Same);
        assert_eq!(c.vault_id, id);
        let mut no_id = SyncConfig { vault_path: Some("/old".into()), ..on() };
        assert_eq!(no_id.bind_vault(Some("/old")), VaultBinding::Changed, "a folder without an id is bound afresh");
        assert_eq!(no_id.vault_id.len(), 32);
        assert_eq!(c.bind_vault(Some("/new")), VaultBinding::Changed);
        assert_ne!(c.vault_id, id);
        assert_eq!(c.vault_id.len(), 32);
        assert_eq!(c.vault_path.as_deref(), Some("/new"));
        // A first bind has no stored path to compare with: treated as new, so no old base can survive it.
        let mut fresh = on();
        let id = fresh.vault_id.clone();
        assert_eq!(fresh.bind_vault(Some("/v")), VaultBinding::Changed);
        assert_ne!(fresh.vault_id, id);
    }

    #[test]
    fn bind_vault_missing() {
        let mut c = SyncConfig { vault_path: Some("/old".into()), vault_id: "a".repeat(32), ..on() };
        let before = c.clone();
        assert_eq!(c.bind_vault(None), VaultBinding::Missing);
        assert_eq!(c, before, "a missing vault changes nothing, so the old base is not mistaken for a new folder");
    }

    #[test]
    fn label_is_sanitised() {
        assert_eq!(sanitise_label("Furkan-MacBook-Air.local"), "Furkan-MacBook-Air");
        assert_eq!(sanitise_label("a/../b\u{202e}c"), "a____b_c");
        assert_eq!(sanitise_label(&"x".repeat(100)).len(), 32);
        assert_eq!(sanitise_label(".local"), "Mac");
        assert_eq!(sanitise_label(""), "Mac");
        let live = default_device_label();
        assert!(!live.is_empty() && live.len() <= 32 && !live.ends_with(".local"), "{live}");
    }

    #[test]
    fn sync_dir_follows_home() {
        let d = vault_sync_dir();
        assert!(d.ends_with(".claude/muya-vault-sync"), "{d:?}");
    }

    #[test]
    fn corrupt_file_load_is_stable_across_calls() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), b"{ not json").unwrap();
        assert_eq!(SyncConfig::load(dir.path()), SyncConfig::load(dir.path()));
        let missing = dir.path().join("none");
        assert_eq!(SyncConfig::load(&missing), SyncConfig::load(&missing));
        assert_eq!(SyncConfig::load(&missing).vault_id, "");
    }

    #[test]
    fn invalid_interval_on_disk_loads_as_off() {
        let dir = tempfile::tempdir().unwrap();
        let bad = SyncConfig { mode: Mode::Interval(7), retention_days: Some(45), device_label: "Desk".into(), vault_path: Some("/v".into()), vault_id: "b".repeat(32), ..on() };
        bad.save(dir.path()).unwrap();
        let c = SyncConfig::load(dir.path());
        assert!(!c.enabled, "an invalid file never starts sync");
        assert!(c.validate().is_ok());
        assert_eq!((c.mode, c.retention_days), (Mode::Realtime, Some(30)), "invalid fields fall back to defaults");
        assert_eq!((c.device_label.as_str(), c.vault_path.as_deref(), c.vault_id.as_str()), ("Desk", Some("/v"), "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"), "valid fields survive");
        // Enabled without a network on disk is just as invalid.
        SyncConfig { enabled: true, network: None, ..SyncConfig::default() }.save(dir.path()).unwrap();
        assert!(!SyncConfig::load(dir.path()).enabled);
        // A valid file is untouched.
        let good = SyncConfig { mode: Mode::Interval(10), ..on() };
        good.save(dir.path()).unwrap();
        assert_eq!(SyncConfig::load(dir.path()), good);
    }
}
