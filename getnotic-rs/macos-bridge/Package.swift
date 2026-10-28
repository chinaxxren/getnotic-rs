// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "GetNoticMacBridge",
    platforms: [.macOS(.v13)],
    products: [
        .library(name: "GetNoticMacBridge", type: .static, targets: ["GetNoticMacBridge"]),
    ],
    targets: [
        .target(name: "GetNoticMacBridge", linkerSettings: [
            .linkedFramework("AppKit"),
            .linkedFramework("ApplicationServices"),
            .linkedFramework("CoreGraphics"),
            .linkedFramework("ImageIO"),
            .linkedFramework("EventKit"),
            .linkedFramework("UserNotifications"),
        ]),
        .testTarget(name: "GetNoticMacBridgeTests", dependencies: ["GetNoticMacBridge"]),
    ]
)
