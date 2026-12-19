// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "AntonMac",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "AntonMac", targets: ["AntonMac"])],
    dependencies: [.package(path: "../ios/JarvisKit")],
    targets: [
        .executableTarget(name: "AntonMac", dependencies: [
            .product(name: "JarvisKit", package: "JarvisKit")
        ]),
        .testTarget(name: "AntonMacTests", dependencies: ["AntonMac"]),
    ]
)
