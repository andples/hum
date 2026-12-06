// swift-tools-version:5.10
import PackageDescription

let package = Package(
    name: "Hum",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "HumKit"),
        .executableTarget(name: "Hum", dependencies: ["HumKit"]),
        .testTarget(name: "HumKitTests", dependencies: ["HumKit"]),
    ]
)
