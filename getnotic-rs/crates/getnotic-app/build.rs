use std::path::PathBuf;
use std::process::Command;

fn main() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref()
        != Some(std::ffi::OsStr::new("macos"))
    {
        return;
    }

    println!("cargo:rerun-if-changed=build.rs");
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
