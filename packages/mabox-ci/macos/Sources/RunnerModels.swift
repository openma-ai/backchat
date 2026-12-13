import Foundation

struct RunnerAppConfig: Codable, Equatable {
  var ciHome: String
  var enableGitHubRunner: Bool
  var enableMaboxWorker: Bool
  var controlUrl: String
  var workerName: String
  var maboxCliPath: String
  var autoStartOnLaunch: Bool

  static func defaultConfig() -> RunnerAppConfig {
    let fm = FileManager.default
    let home = NSHomeDirectory()
    let ciHome = fm.fileExists(atPath: "/Volumes/Media/mabox-ci")
      ? "/Volumes/Media/mabox-ci"
      : (fm.fileExists(atPath: "/Volumes/Media")
          ? "/Volumes/Media/mabox-ci"
          : (home as NSString).appendingPathComponent(".mabox-ci"))

    let defaultCliCandidates = [
      (home as NSString).appendingPathComponent(".t3/projects/t3code-mabox/packages/mabox-ci/src/cli.ts"),
      "/Volumes/Media/workspaces/t3code-mabox/packages/mabox-ci/src/cli.ts",
    ]
    let maboxCliPath = defaultCliCandidates.first { fm.fileExists(atPath: $0) } ?? ""
    let hostSlug = Host.current().localizedName?
      .lowercased()
      .replacingOccurrences(of: "[^a-z0-9-]+", with: "-", options: .regularExpression)
      .trimmingCharacters(in: CharacterSet(charactersIn: "-")) ?? "mac-runner"

    return RunnerAppConfig(
      ciHome: ciHome,
      enableGitHubRunner: true,
      enableMaboxWorker: !maboxCliPath.isEmpty,
      controlUrl: "https://ci.openma.ai",
      workerName: fm.fileExists(atPath: "/Volumes/Media/mabox-ci") ? "mac-m6-external-ssd" : hostSlug,
      maboxCliPath: maboxCliPath,
      autoStartOnLaunch: true
    )
  }

  static var configFileURL: URL {
    URL(fileURLWithPath: NSHomeDirectory())
      .appendingPathComponent(".mabox", isDirectory: true)
      .appendingPathComponent("runner-app.json")
  }

  static func load() -> RunnerAppConfig {
    guard let data = try? Data(contentsOf: configFileURL),
          let decoded = try? JSONDecoder().decode(RunnerAppConfig.self, from: data)
    else {
      return defaultConfig()
    }
    return decoded
  }

  func save() throws {
    let dir = Self.configFileURL.deletingLastPathComponent()
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    let data = try encoder.encode(self)
    try data.write(to: Self.configFileURL, options: .atomic)
  }
}

struct SyspolicydHealth: Equatable {
  let pid: Int32
  let cpuPercent: Double
  let rssMb: Int

  var isWedged: Bool {
    cpuPercent >= 350.0 && rssMb >= 1500
  }

  var isElevated: Bool {
    !isWedged && (cpuPercent >= 150.0 || rssMb >= 800)
  }
}

struct DiskHealth: Equatable {
  let path: String
  let freeGb: Double
  let totalGb: Double

  var isCritical: Bool { freeGb < 15.0 }
  var isLow: Bool { freeGb >= 15.0 && freeGb < 35.0 }
}

struct GitHubRunnerRegistration: Equatable {
  let configured: Bool
  let runnerName: String?
  let repoOrOrgUrl: String?
}

struct GcReport: Equatable {
  let timestamp: Date
  let stagingRemoved: Int
  let logsRemoved: Int
  let cachesRemoved: Int
  let freedMb: Double

  var summary: String {
    if stagingRemoved == 0 && logsRemoved == 0 && cachesRemoved == 0 {
      return "Clean — nothing stale to remove"
    }
    return String(
      format: "Freed %.0f MB (%d staging, %d logs, %d caches)",
      freedMb,
      stagingRemoved,
      logsRemoved,
      cachesRemoved
    )
  }
}

struct RunnerLogEntry: Identifiable, Equatable {
  let id = UUID()
  let timestamp: Date
  let source: String
  let message: String
  let isError: Bool
}

enum ManagedServiceState: Equatable {
  case stopped
  case starting
  case running(pid: Int32)
  case external(pid: Int32)
  case failed(String)

  var isActive: Bool {
    switch self {
    case .starting, .running, .external:
      return true
    case .stopped, .failed:
      return false
    }
  }

  var label: String {
    switch self {
    case .stopped:
      return "Stopped"
    case .starting:
      return "Starting…"
    case .running(let pid):
      return "Managed (PID \(pid))"
    case .external(let pid):
      return "External (PID \(pid))"
    case .failed(let msg):
      return "Error: \(msg)"
    }
  }
}
