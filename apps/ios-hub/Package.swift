// swift-tools-version: 5.9
import PackageDescription

let package = Package(
  name: "BackchatHub",
  platforms: [
    .iOS(.v17)
  ],
  products: [
    .library(name: "BackchatHubApp", targets: ["BackchatHubApp"])
  ],
  targets: [
    .target(
      name: "BackchatHubApp",
      path: "Sources/BackchatHubApp"
    )
  ]
)
