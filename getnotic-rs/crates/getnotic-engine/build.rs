use std::path::PathBuf;
use std::process::Command;

fn main() {
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("macos")) {
        return;
    }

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
    let swift_usr = swift
        .parent()
        .and_then(|bin| bin.parent())
        .expect("swift executable has no toolchain usr directory");
    let toolchain = swift_usr
        .parent()
        .expect("swift executable has no toolchain directory");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    for runtime in [
        toolchain.join("usr/lib/swift/macosx"),
        toolchain.join("usr/lib/swift-5.5/macosx"),
    ] {
        if runtime.is_dir() {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", runtime.display());
        }
    }
}
