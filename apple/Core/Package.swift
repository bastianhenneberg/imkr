// swift-tools-version: 6.0

// The Rust core (mobile/core) as one Swift module: its static library for
// the simulator in an XCFramework, and the Swift that UniFFI generates for
// it. apple/build.sh makes both; neither is committed.
import PackageDescription

let package = Package(
    name: "ImkrCore",
    platforms: [.iOS(.v17)],
    products: [.library(name: "ImkrCore", targets: ["ImkrCore"])],
    targets: [
        .binaryTarget(name: "ImkrMobileFFI", path: "ImkrMobileFFI.xcframework"),
        .target(name: "ImkrCore", dependencies: ["ImkrMobileFFI"], path: "Sources/ImkrCore"),
    ]
)
