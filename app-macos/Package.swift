// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "Heavy",
    platforms: [.macOS(.v14)],
    targets: [
        .executableTarget(name: "Heavy"),
        .testTarget(name: "HeavyTests", dependencies: ["Heavy"]),
    ]
)
