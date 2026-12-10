// Supplies the app version (repo-root package.json) to the sidecar as MUYA_APP_VERSION.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let pkg = manifest.join("../../../package.json");
    println!("cargo:rerun-if-changed={}", pkg.display());
    let text = std::fs::read_to_string(&pkg)
        .unwrap_or_else(|e| panic!("muya-mcp build.rs: cannot read {}: {e}", pkg.display()));
    let version = text
        .lines()
        .find_map(|l| {
            // Top-level key only (two-space indent), never a nested "version".
            let rest = l.strip_prefix("  \"version\"")?.trim_start().strip_prefix(':')?;
            let rest = rest.trim().trim_end_matches(',').trim();
            rest.strip_prefix('"')?.strip_suffix('"').map(str::to_string)
        })
        .unwrap_or_else(|| panic!("muya-mcp build.rs: no \"version\" field in {}", pkg.display()));
    println!("cargo:rustc-env=MUYA_APP_VERSION={version}");
}
