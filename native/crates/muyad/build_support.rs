/// Embeds info.plist into the executable (__TEXT,__info_plist). A launchd-started daemon has no bundle Info.plist of
/// its own, and it is the "responsible process" macOS holds accountable for the files its children (shells, Claude)
/// touch: without usage strings the Documents/Desktop/Downloads access of those children fails with "Operation not
/// permitted" and no readable prompt. See docs/prd-native-beta.progress.md.
pub fn embed_info_plist(mut plist: std::path::PathBuf) {
    println!("cargo:rerun-if-changed={}", plist.display());
    // D17: the e2e daemon's embedded identity is the e2e one, so no e2e binary names a production id.
    if std::env::var_os("CARGO_FEATURE_E2E").is_some() {
        let text = std::fs::read_to_string(&plist).unwrap();
        let e2e = text.replace("<string>com.staunch.muya.", "<string>com.staunch.muya.e2e.");
        assert_ne!(text, e2e, "info.plist has no com.staunch.muya identifier to rename");
        plist = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("info.plist");
        std::fs::write(&plist, e2e).unwrap();
    }
    // The daemon's own id, as a compile-time constant (an e2e build reports its renamed one).
    let text = std::fs::read_to_string(&plist).unwrap();
    let id = text
        .split("<key>CFBundleIdentifier</key>")
        .nth(1)
        .and_then(|t| t.split("<string>").nth(1))
        .and_then(|t| t.split("</string>").next())
        .expect("info.plist has no CFBundleIdentifier");
    println!("cargo:rustc-env=MUYA_DAEMON_BUNDLE_ID={id}");
    println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
}
