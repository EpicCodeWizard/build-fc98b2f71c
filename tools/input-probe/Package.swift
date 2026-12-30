// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "InputProbe",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [.library(name: "InputProbe", targets: ["InputProbe"])],
    targets: [
        .target(name: "InputProbe", swiftSettings: [.swiftLanguageMode(.v5)]),
    ]
)
