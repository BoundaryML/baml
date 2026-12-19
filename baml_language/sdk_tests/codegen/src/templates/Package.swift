// swift-tools-version: 6.1
import PackageDescription

let package = Package(
    name: "__PACKAGE_NAME__",
    platforms: [
        .macOS(.v13)
    ],
    dependencies: [
        .package(path: "../../../../../sdks/swift")
    ],
    targets: [
        .target(
            name: "Baml",
            dependencies: [
                .product(name: "BamlBridge", package: "swift")
            ],
            path: "Sources/Baml"
        ),
        .testTarget(
            name: "BamlTests",
            dependencies: ["Baml"],
            path: "Tests/BamlTests"
        ),
    ]
)
