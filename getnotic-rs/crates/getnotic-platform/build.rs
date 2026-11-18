fn main() {
    println!("cargo:rerun-if-changed=../../macos-bridge/Package.swift");
    println!("cargo:rerun-if-changed=../../macos-bridge/Sources");
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("macos")) {
        return;
    }
    let root = std::path::Path::new("../../macos-bridge")
        .canonicalize()
        .expect("macOS bridge directory is missing");
    let configuration =
        (std::env::var("PROFILE").as_deref() == Ok("release")).then_some("--configuration");
    let mut build = std::process::Command::new("swift");
    build.args(["build", "--package-path"]).arg(&root);
    if configuration.is_some() {
        build.args(["--configuration", "release"]);
    }
    let status = build
        .status()
        .expect("swift is required to build the macOS bridge");
    assert!(status.success(), "macOS bridge build failed");
    let profile = std::process::Command::new("swift")
        .args(["build", "--package-path"])
        .arg(&root)
        .args(
            configuration
                .map(|_| ["--configuration", "release"])
                .into_iter()
                .flatten(),
        )
        .args(["--show-bin-path"])
        .output()
        .expect("swift is required to locate the macOS bridge")
        .stdout;
    let profile = std::path::PathBuf::from(
        String::from_utf8(profile)
            .expect("swift path is UTF-8")
            .trim(),
    );
    println!("cargo:rustc-link-search=native={}", profile.display());
    println!("cargo:rustc-link-lib=static=GetNoticMacBridge");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!(
        "cargo:rustc-link-arg=-Wl,-rpath,/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"
    );
    for framework in [
        "AppKit",
        "ApplicationServices",
        "CoreGraphics",
        "EventKit",
        "UserNotifications",
        "Network",
        "Speech",
        "AVFoundation",
        "CoreMedia",
        "SwiftUI",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    // Translation was introduced after the app's deployment target.
    println!("cargo:rustc-link-lib=framework:+verbatim=Translation");
}
