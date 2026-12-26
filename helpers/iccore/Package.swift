// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "mosaic-iccore",
    platforms: [.macOS(.v13)],
    targets: [
        .executableTarget(
            name: "mosaic-iccore",
            path: "Sources",
            linkerSettings: [.linkedFramework("ImageCaptureCore")]
        )
    ]
)
