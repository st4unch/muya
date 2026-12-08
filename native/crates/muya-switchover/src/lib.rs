//! Shared logic for switching between classic Muya (Tauri) and Muya Native.
//!
//! Pure and testable: no Tauri, no UI. Platform actions (download, codesign,
//! Trash, launch) are behind the traits in [`swap`] and [`verify`].

pub mod feed;
pub mod launchd;
pub mod manifest;
pub mod offer;
pub mod swap;
pub mod sysplatform;
pub mod target;
pub mod v5;
pub mod verify;
pub mod version;

/// Apple Developer Team ID every shipped Muya app must be signed with. Compiled in,
/// never read from a manifest.
pub const TEAM_ID: &str = "7PG95YYJ64";
pub const CLASSIC_BUNDLE_ID: &str = "com.staunch.muya";
pub const NATIVE_BUNDLE_ID: &str = "com.staunch.muya.native";

/// D17: the e2e build's namespace. Its env overrides (launchd labels, app ids) are honoured only inside it.
#[cfg(feature = "e2e")]
pub const E2E_NAMESPACE: &str = "com.staunch.muya.e2e";

/// `com.staunch.muya.e2e` itself or a dotted child of it; never a mere string prefix (`…e2evil`).
#[cfg(feature = "e2e")]
pub fn in_e2e_namespace(id: &str) -> bool {
    // Ids end up inside a code requirement (`identifier "…"`): label characters only, no quotes or spaces.
    launchd::label_is_safe(id)
        && (id == E2E_NAMESPACE
        || id
            .strip_prefix(E2E_NAMESPACE)
            .and_then(|r| r.strip_prefix('.'))
            .is_some_and(|r| !r.is_empty()))
}

/// Marker the freshly launched app writes so the old app knows it is safe to go.
pub fn healthy_marker_path(support_dir: &std::path::Path) -> std::path::PathBuf {
    support_dir.join("switchover").join("native-healthy.json")
}
pub fn state_path(support_dir: &std::path::Path) -> std::path::PathBuf {
    support_dir.join("switchover").join("switch.json")
}
