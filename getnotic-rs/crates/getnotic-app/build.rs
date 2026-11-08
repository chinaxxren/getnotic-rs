use std::path::PathBuf;
use std::process::Command;

fn embed_windows_icon() {
    let icon = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is not set"),
    )
    .join("../../packaging/icons/getnotic.ico");
    assert!(
        icon.is_file(),
        "Windows app icon is missing: {}",
        icon.display()
    );
    println!("cargo:rerun-if-changed={}", icon.display());
    let icon = icon.to_string_lossy();
    winresource::WindowsResource::new()
        .set_icon(&icon)
        .compile()
        .expect("failed to embed the Windows app icon");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() == Some(std::ffi::OsStr::new("windows")) {
        embed_windows_icon();
        return;
    }
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("macos")) {
        return;
    }

    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

    let swift = Command::new("xcrun")
        .args(["--find", "swift"])
        .output()
        .expect("xcrun is required to locate the Swift runtime");
    assert!(swift.status.success(), "xcrun could not locate swift");
    let swift = PathBuf::from(
        String::from_utf8(swift.stdout)
            .expect("xcrun returned a non-UTF-8 path")
            .trim(),
    );
    let runtime = swift
        .parent()
        .and_then(|usr| usr.parent())
        .map(|toolchain| toolchain.join("lib/swift/macosx"))
        .expect("swift executable has no toolchain root");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", runtime.display());
}
