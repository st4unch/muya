//! AC-46 of docs/prd-mcp-gateway.md: the stable copy of the MCP helper that `muyad` refreshes at its start receives
//! the native sidecar, and follows the bundled file when that is replaced. `dirs_next::data_dir` reads HOME, so the
//! call runs in a child process of its own (this test binary, re-run on the one test that asks for it).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// FNV-1a suffix of the Phase 2 tool list (AC-17).
const TOOLS_HASH: &str = "9b1dc852";

fn sidecar() -> PathBuf {
    let native = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = native.join("target/sidecar-test");
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--locked", "-p", "muya-mcp", "--bin", "muya-ssh-mcp", "--target-dir"])
        .arg(&target)
        .env("CARGO_INCREMENTAL", "0")
        .current_dir(&native)
        .output()
        .expect("could not run cargo to build the sidecar");
    assert!(out.status.success(), "building the sidecar failed:\n{}", String::from_utf8_lossy(&out.stderr));
    target.join("debug/muya-ssh-mcp")
}

/// Only does anything when the parent test asks: calls the function under test and prints what it returned.
#[test]
fn stable_copy_child() {
    if let Ok(exe) = std::env::var("MUYA_STABLE_CHILD_EXE") {
        let p = muya_core::app_location::stable_mcp_binary(Path::new(&exe)).expect("stable_mcp_binary");
        println!("STABLE-PATH:{}", p.display());
    }
}

fn ask_child(home: &Path, muyad: &Path) -> PathBuf {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "stable_copy_child", "--nocapture", "--test-threads=1"])
        .env("HOME", home)
        .env("MUYA_STABLE_CHILD_EXE", muyad)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // libtest prints "test name ... " in front of captured-off output, so the marker is not at the line start.
    let after = text.split("STABLE-PATH:").nth(1).unwrap_or_else(|| panic!("no path in {text}"));
    PathBuf::from(after.lines().next().unwrap())
}

#[test]
fn stable_copy_receives_the_native_sidecar() {
    let native = sidecar();
    let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("muya-stable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let macos = root.join("Muya.app/Contents/MacOS");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&macos).unwrap();
    let muyad = macos.join("muyad");
    std::fs::write(&muyad, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&muyad, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bundled = macos.join("muya-ssh-mcp");
    std::fs::copy(&native, &bundled).unwrap();

    let stable = ask_child(&home, &muyad);
    assert!(stable.starts_with(home.join("Library/Application Support/com.staunch.muya/bin")), "{}", stable.display());
    assert_eq!(std::fs::read(&stable).unwrap(), std::fs::read(&native).unwrap(), "the copy is the native sidecar");
    let version = Command::new(&stable).arg("--version").env("HOME", &home).output().unwrap();
    let line = String::from_utf8_lossy(&version.stdout).trim().to_string();
    assert!(line.ends_with(&format!("+tools-{TOOLS_HASH}")), "{line}");

    // The bundled file is replaced by a different executable: the next call makes the copy follow it.
    std::fs::remove_file(&bundled).unwrap();
    std::fs::write(&bundled, "#!/bin/sh\necho muya-mcp 0.0.0+tools-00000000\n").unwrap();
    std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o755)).unwrap();
    let again = ask_child(&home, &muyad);
    assert_eq!(again, stable);
    assert_eq!(std::fs::read(&again).unwrap(), std::fs::read(&bundled).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}
