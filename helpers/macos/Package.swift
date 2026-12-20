// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "computer-use-helper",
    platforms: [.macOS(.v12)],
    targets: [
        .executableTarget(
            name: "computer-use-helper-macos",
            path: "Sources/computer-use-helper-macos",
            linkerSettings: [
                .linkedFramework("AppKit"),
                .linkedFramework("ApplicationServices"),
                .linkedFramework("CoreGraphics"),
            ]
        )
    ]
)
