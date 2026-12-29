//! Fails the build when the pinned libghostty-vt from native/scripts/ghostty-env.sh is not
//! available through pkg-config: libghostty-vt-sys would otherwise silently clone and build
//! Ghostty from the network (Faz 0 S1 finding).
mod build_support;

fn main() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    build_support::embed_info_plist(manifest.join("info.plist"));
    e2e_ledger();
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    let ok = std::process::Command::new("pkg-config")
        .args(["--exists", "libghostty-vt-static"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        panic!("libghostty-vt not found via pkg-config: run `eval \"$(native/scripts/ghostty-env.sh)\"` first");
    }
}

/// D25 on the e2e variant (AC59): the re-cut old e2e ptyd is no released build, so the e2e muyad may carry its cdhash
/// from `MUYA_E2E_LEDGER` (a file of ledger lines). Only under the `e2e` feature; the shipping ledger never changes.
fn e2e_ledger() {
    if std::env::var_os("CARGO_FEATURE_E2E").is_none() {
        return;
    }
    println!("cargo:rerun-if-env-changed=MUYA_E2E_LEDGER");
    let text = match std::env::var("MUYA_E2E_LEDGER") {
        Ok(p) if !p.is_empty() => {
            println!("cargo:rerun-if-changed={p}");
            std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("MUYA_E2E_LEDGER {p}: {e}"))
        }
        _ => String::new(),
    };
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("e2e-ledger.txt"), text).unwrap();
}
