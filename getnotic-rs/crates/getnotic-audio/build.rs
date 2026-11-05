fn main() {
    println!(
        "cargo:rerun-if-changed=../../macos-bridge/Sources/GetNoticMacBridge/GetNoticMacBridge.swift"
    );
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() != Some(std::ffi::OsStr::new("macos")) {
        return;
    }
    let root = std::path::Path::new("../../macos-bridge")
        .canonicalize()
        .expect("macOS bridge directory is missing");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let mut build = std::process::Command::new("swift");
    build.args(["build", "--package-path"]).arg(&root);
    if release {
        build.args(["--configuration", "release"]);
    }
    let status = build
        .status()
        .expect("swift is required to build the macOS bridge");
    assert!(status.success(), "macOS bridge build failed");
    println!(
        "cargo:rustc-link-search=native={}",
        std::path::PathBuf::from(
            String::from_utf8(
                std::process::Command::new("swift")
                    .args(["build", "--package-path"])
                    .arg(&root)
                    .args(
                        release
                            .then_some(["--configuration", "release"])
                            .into_iter()
                            .flatten()
                    )
                    .args(["--show-bin-path"])
                    .output()
                    .expect("swift is required to locate the macOS bridge")
                    .stdout
            )
            .expect("swift path is UTF-8")
            .trim()
        )
        .display()
    );
    println!("cargo:rustc-link-lib=static=GetNoticMacBridge");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!(
        "cargo:rustc-link-arg=-Wl,-rpath,/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"
    );
    for framework in [
        "AppKit",
        "ApplicationServices",
        "CoreGraphics",
        "ImageIO",
        "UserNotifications",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
