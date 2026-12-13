import AppKit
import Darwin
import Foundation
import ServiceManagement

@MainActor
final class RunnerSupervisor: ObservableObject {
  @Published var config: RunnerAppConfig
  @Published var ghRunnerState: ManagedServiceState = .stopped
  @Published var maboxWorkerState: ManagedServiceState = .stopped
  @Published var ghRegistration = GitHubRunnerRegistration(
    configured: false,
    runnerName: nil,
    repoOrOrgUrl: nil
  )
  @Published var activeJobPid: Int32? = nil
  @Published var diskHealth: DiskHealth? = nil
  @Published var syspolicyd: SyspolicydHealth? = nil
  @Published var lastGcReport: GcReport? = nil
  @Published var isRunningGc = false
  @Published var isConfiguringRunner = false
  @Published var statusBanner: String? = nil
  @Published var logs: [RunnerLogEntry] = []
  @Published var launchAtLoginEnabled = false

  private var ghProcess: Process?
  private var workerProcess: Process?
  private var healthTimer: Timer?
  private let maxLogEntries = 250

  init() {
    self.config = RunnerAppConfig.load()
    self.launchAtLoginEnabled = Self.readLaunchAtLogin()
    refreshStatus()
    startHealthTimer()
    if config.autoStartOnLaunch {
      Task { @MainActor [weak self] in
        self?.startEnabledServicesIfIdle()
      }
    }
  }

  var ghRunnerDir: String {
    (config.ciHome as NSString).appendingPathComponent("gh-runner")
  }

  var hooksDir: String {
    (config.ciHome as NSString).appendingPathComponent("hooks")
  }

  var overallSeverity: String {
    if syspolicyd?.isWedged == true || diskHealth?.isCritical == true {
      return "warning"
    }
    if activeJobPid != nil {
      return "busy"
    }
    if ghRunnerState.isActive || maboxWorkerState.isActive {
      return "online"
    }
    return "offline"
  }

  var menuBarIconName: String {
    switch overallSeverity {
    case "warning":
      return "exclamationmark.triangle.fill"
    case "busy":
      return "bolt.horizontal.circle.fill"
    case "online":
      return "shippingbox.fill"
    default:
      return "shippingbox"
    }
  }

  var overallStatusTitle: String {
    if syspolicyd?.isWedged == true {
      return "syspolicyd Wedged"
    }
    if diskHealth?.isCritical == true {
      return "Low Disk Space"
    }
    if activeJobPid != nil {
      return "Building Job"
    }
    if ghRunnerState.isActive || maboxWorkerState.isActive {
      return "Online · Idle"
    }
    return "Stopped"
  }

  var hasExternalRunnerConflict: Bool {
    if case .external = ghRunnerState { return true }
    if case .external = maboxWorkerState { return true }
    return false
  }

  func appendLog(_ source: String, _ message: String, isError: Bool = false) {
    let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return }
    for line in trimmed.components(separatedBy: .newlines) where !line.isEmpty {
      logs.append(RunnerLogEntry(timestamp: Date(), source: source, message: line, isError: isError))
    }
    if logs.count > maxLogEntries {
      logs.removeFirst(logs.count - maxLogEntries)
    }
  }

  func saveConfig(_ next: RunnerAppConfig) {
    config = next
    do {
      try next.save()
      appendLog("app", "Saved configuration (CI home: \(next.ciHome))")
      ensureHooksInstalled()
      refreshStatus()
    } catch {
      appendLog("app", "Failed to save config: \(error.localizedDescription)", isError: true)
    }
  }

  func saveMaboxWorkerToken(_ token: String) {
    let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
    let dir = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".mabox", isDirectory: true)
    let file = dir.appendingPathComponent("ci-worker-token")
    do {
      try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
      try trimmed.write(to: file, atomically: true, encoding: .utf8)
      try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
      appendLog("app", "Saved Mabox CI worker token (0600)")
    } catch {
      appendLog("app", "Failed to write worker token: \(error.localizedDescription)", isError: true)
    }
  }

  func readMaboxWorkerToken() -> String {
    let file = URL(fileURLWithPath: NSHomeDirectory())
      .appendingPathComponent(".mabox/ci-worker-token")
    return (try? String(contentsOf: file, encoding: .utf8))?
      .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
  }

  // MARK: - Launch at Login & System Settings

  private static func readLaunchAtLogin() -> Bool {
    SMAppService.mainApp.status == .enabled
  }

  func setLaunchAtLogin(_ enabled: Bool) {
    do {
      if enabled {
        try SMAppService.mainApp.register()
      } else {
        try SMAppService.mainApp.unregister()
      }
      launchAtLoginEnabled = Self.readLaunchAtLogin()
      appendLog("app", "Launch at login \(launchAtLoginEnabled ? "enabled" : "disabled")")
    } catch {
      launchAtLoginEnabled = Self.readLaunchAtLogin()
      appendLog("app", "Launch at login failed: \(error.localizedDescription)", isError: true)
    }
  }

  func openDeveloperToolsSettings() {
    if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_DevTools") {
      NSWorkspace.shared.open(url)
    }
  }

  func revealCiHomeInFinder() {
    let url = URL(fileURLWithPath: config.ciHome)
    NSWorkspace.shared.activateFileViewerSelecting([url])
  }

  func revealAppInFinder() {
    NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
  }

  // MARK: - Process Supervision (Inherits Mabox Runner.app TCC Developer Tools)

  func startEnabledServicesIfIdle() {
    refreshStatus()
    if config.enableGitHubRunner, case .stopped = ghRunnerState, ghRegistration.configured {
      startGitHubRunner()
    }
    if config.enableMaboxWorker, case .stopped = maboxWorkerState, !config.maboxCliPath.isEmpty {
      startMaboxWorker()
    }
  }

  func startAll() {
    if config.enableGitHubRunner {
      startGitHubRunner()
    }
    if config.enableMaboxWorker {
      startMaboxWorker()
    }
  }

  func stopAll() {
    stopGitHubRunner()
    stopMaboxWorker()
    refreshStatus()
  }

  func restartAll() {
    stopAll()
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in
      self?.startAll()
    }
  }

  /// Stops legacy shell/LaunchAgent runners and launches them directly under Mabox Runner.app
  /// so child jobs inherit this app bundle's macOS Developer Tools authorization.
  func adoptExternalRunners() {
    appendLog("app", "Adopting external runners into Mabox Runner.app process tree…")
    let uid = getuid()
    let plistPath = (NSHomeDirectory() as NSString).appendingPathComponent(
      "Library/LaunchAgents/ai.openma.mabox-ci-worker.plist"
    )
    _ = runSync("/bin/launchctl", ["bootout", "gui/\(uid)", plistPath])
    _ = runSync("/bin/launchctl", ["bootout", "gui/\(uid)/ai.openma.mabox-ci-worker"])

    if case .external(let pid) = ghRunnerState {
      kill(pid, SIGTERM)
    }
    if case .external(let pid) = maboxWorkerState {
      kill(pid, SIGTERM)
    }

    DispatchQueue.main.asyncAfter(deadline: .now() + 1.2) { [weak self] in
      guard let self else { return }
      self.refreshStatus()
      self.startAll()
    }
  }

  func startGitHubRunner() {
    guard ghProcess == nil else { return }
    let listenerPath = (ghRunnerDir as NSString).appendingPathComponent("bin/Runner.Listener")
    guard FileManager.default.isExecutableFile(atPath: listenerPath) else {
      ghRunnerState = .failed("Not installed")
      appendLog("gh-runner", "Runner not found at \(ghRunnerDir). Configure it in Setup.", isError: true)
      return
    }
    if !ghRegistration.configured {
      ghRunnerState = .failed("Not configured")
      appendLog("gh-runner", "Runner is not configured yet (.runner missing).", isError: true)
      return
    }
    if let externalPid = detectExternalProcess(matching: listenerPath) {
      ghRunnerState = .external(pid: externalPid)
      appendLog("gh-runner", "External Runner.Listener already active (PID \(externalPid))")
      return
    }

    ensureHooksInstalled()
    ghRunnerState = .starting

    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: listenerPath)
    proc.arguments = ["run"]
    proc.currentDirectoryURL = URL(fileURLWithPath: ghRunnerDir)
    proc.environment = buildRunnerEnvironment(includeDotEnv: true)

    let outPipe = Pipe()
    let errPipe = Pipe()
    proc.standardOutput = outPipe
    proc.standardError = errPipe
    attachLogPipe(outPipe, source: "gh-runner", isError: false)
    attachLogPipe(errPipe, source: "gh-runner", isError: true)

    proc.terminationHandler = { [weak self] finished in
      Task { @MainActor [weak self] in
        guard let self else { return }
        if self.ghProcess === finished {
          self.ghProcess = nil
          if finished.terminationStatus == 0 || finished.terminationReason == .uncaughtSignal {
            self.ghRunnerState = .stopped
          } else {
            self.ghRunnerState = .failed("Exit \(finished.terminationStatus)")
          }
          self.appendLog("gh-runner", "Exited (code \(finished.terminationStatus))")
        }
      }
    }

    do {
      try proc.run()
      // Put in its own process group so stopping kills the full worker tree with zero orphans.
      setpgid(proc.processIdentifier, proc.processIdentifier)
      ghProcess = proc
      ghRunnerState = .running(pid: proc.processIdentifier)
      appendLog("gh-runner", "Started Runner.Listener (PID \(proc.processIdentifier))")
    } catch {
      ghRunnerState = .failed(error.localizedDescription)
      appendLog("gh-runner", "Failed to start: \(error.localizedDescription)", isError: true)
    }
  }

  func stopGitHubRunner() {
    guard let proc = ghProcess else {
      if case .running = ghRunnerState { ghRunnerState = .stopped }
      return
    }
    let pid = proc.processIdentifier
    ghProcess = nil
    terminateProcessGroup(pid: pid, label: "gh-runner")
    ghRunnerState = .stopped
  }

  func startMaboxWorker() {
    guard workerProcess == nil else { return }
    guard !config.maboxCliPath.isEmpty, FileManager.default.fileExists(atPath: config.maboxCliPath) else {
      maboxWorkerState = .failed("cli.ts missing")
      return
    }
    guard let nodeBin = resolveNodeBinary() else {
      maboxWorkerState = .failed("node not found")
      appendLog("mabox-ci", "Could not locate node binary in PATH", isError: true)
      return
    }
    if let externalPid = detectExternalProcess(matching: "packages/mabox-ci/src/cli.ts") {
      maboxWorkerState = .external(pid: externalPid)
      appendLog("mabox-ci", "External mabox-ci worker already active (PID \(externalPid))")
      return
    }

    maboxWorkerState = .starting
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: nodeBin)
    proc.arguments = [
      config.maboxCliPath,
      "worker",
      "--control", config.controlUrl,
      "--home", config.ciHome,
      "--name", config.workerName,
    ]
    proc.currentDirectoryURL = URL(fileURLWithPath: config.ciHome)
    proc.environment = buildRunnerEnvironment(includeDotEnv: false)

    let outPipe = Pipe()
    let errPipe = Pipe()
    proc.standardOutput = outPipe
    proc.standardError = errPipe
    attachLogPipe(outPipe, source: "mabox-ci", isError: false)
    attachLogPipe(errPipe, source: "mabox-ci", isError: true)

    proc.terminationHandler = { [weak self] finished in
      Task { @MainActor [weak self] in
        guard let self else { return }
        if self.workerProcess === finished {
          self.workerProcess = nil
          if finished.terminationStatus == 0 || finished.terminationReason == .uncaughtSignal {
            self.maboxWorkerState = .stopped
          } else {
            self.maboxWorkerState = .failed("Exit \(finished.terminationStatus)")
          }
          self.appendLog("mabox-ci", "Exited (code \(finished.terminationStatus))")
        }
      }
    }

    do {
      try FileManager.default.createDirectory(atPath: config.ciHome, withIntermediateDirectories: true)
      try proc.run()
      setpgid(proc.processIdentifier, proc.processIdentifier)
      workerProcess = proc
      maboxWorkerState = .running(pid: proc.processIdentifier)
      appendLog("mabox-ci", "Started worker '\(config.workerName)' (PID \(proc.processIdentifier))")
    } catch {
      maboxWorkerState = .failed(error.localizedDescription)
      appendLog("mabox-ci", "Failed to start: \(error.localizedDescription)", isError: true)
    }
  }

  func stopMaboxWorker() {
    guard let proc = workerProcess else {
      if case .running = maboxWorkerState { maboxWorkerState = .stopped }
      return
    }
    let pid = proc.processIdentifier
    workerProcess = nil
    terminateProcessGroup(pid: pid, label: "mabox-ci")
    maboxWorkerState = .stopped
  }

  func terminateManagedProcessesForQuit() {
    if let pid = ghProcess?.processIdentifier {
      kill(-pid, SIGTERM)
      kill(pid, SIGTERM)
    }
    if let pid = workerProcess?.processIdentifier {
      kill(-pid, SIGTERM)
      kill(pid, SIGTERM)
    }
    ghProcess = nil
    workerProcess = nil
  }

  private func terminateProcessGroup(pid: Int32, label: String) {
    appendLog(label, "Stopping process group \(pid)…")
    kill(-pid, SIGTERM)
    kill(pid, SIGTERM)
    DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 3.0) {
      if kill(pid, 0) == 0 {
        kill(-pid, SIGKILL)
        kill(pid, SIGKILL)
      }
    }
  }

  // MARK: - GitHub Runner Self-Service Setup (For Any User)

  func configureGitHubRunner(repoUrl: String, token: String, runnerName: String, labels: String) {
    let trimmedUrl = repoUrl.trimmingCharacters(in: .whitespacesAndNewlines)
    let trimmedToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
    let trimmedName = runnerName.trimmingCharacters(in: .whitespacesAndNewlines)
    let trimmedLabels = labels.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmedUrl.isEmpty, !trimmedToken.isEmpty else {
      statusBanner = "Repository URL and registration token are required."
      return
    }

    isConfiguringRunner = true
    statusBanner = "Configuring GitHub Actions runner…"
    stopGitHubRunner()

    let targetDir = ghRunnerDir
    let ciHome = config.ciHome
    let env = buildRunnerEnvironment(includeDotEnv: false)

    Task.detached(priority: .userInitiated) { [weak self] in
      let supervisor = self
      let fm = FileManager.default
      do {
        try fm.createDirectory(atPath: targetDir, withIntermediateDirectories: true)
      } catch {
        let errText = error.localizedDescription
        await MainActor.run {
          supervisor?.isConfiguringRunner = false
          supervisor?.statusBanner = "Failed to create \(targetDir): \(errText)"
        }
        return
      }

      let configSh = (targetDir as NSString).appendingPathComponent("config.sh")
      if !fm.fileExists(atPath: configSh) {
        await MainActor.run {
          supervisor?.appendLog("setup", "Downloading latest actions-runner-osx-arm64…")
          supervisor?.statusBanner = "Downloading GitHub Actions runner for Apple Silicon…"
        }
        let downloadCmd = """
        set -euo pipefail
        cd "\(targetDir)"
        url="$(curl -fsSL https://api.github.com/repos/actions/runner/releases/latest | /usr/bin/python3 -c 'import json,sys; assets=json.load(sys.stdin)["assets"]; print(next(a["browser_download_url"] for a in assets if "osx-arm64-" in a["name"] and a["name"].endswith(".tar.gz")))')"
        curl -fsSL "$url" -o runner.tar.gz
        tar xzf runner.tar.gz
        rm -f runner.tar.gz
        xattr -dr com.apple.quarantine "\(targetDir)" 2>/dev/null || true
        """
        let dlRes = Self.runShellSync(downloadCmd, env: env)
        if dlRes.exitCode != 0 {
          let dlOut = dlRes.output
          await MainActor.run {
            supervisor?.isConfiguringRunner = false
            supervisor?.statusBanner = "Download failed: \(dlOut.prefix(160))"
            supervisor?.appendLog("setup", dlOut, isError: true)
          }
          return
        }
      }

      await MainActor.run {
        supervisor?.appendLog("setup", "Registering runner '\(trimmedName)' with \(trimmedUrl)…")
        supervisor?.statusBanner = "Registering runner…"
      }

      var args = [
        configSh,
        "--unattended",
        "--replace",
        "--url", trimmedUrl,
        "--token", trimmedToken,
        "--name", trimmedName.isEmpty ? "mabox-mac-runner" : trimmedName,
      ]
      if !trimmedLabels.isEmpty {
        args += ["--labels", trimmedLabels]
      }

      let proc = Process()
      proc.executableURL = URL(fileURLWithPath: "/bin/bash")
      proc.arguments = args
      proc.currentDirectoryURL = URL(fileURLWithPath: targetDir)
      proc.environment = env
      let pipe = Pipe()
      proc.standardOutput = pipe
      proc.standardError = pipe

      var exitCode: Int32 = 1
      var output = ""
      do {
        try proc.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        proc.waitUntilExit()
        exitCode = proc.terminationStatus
        output = String(data: data, encoding: .utf8) ?? ""
      } catch {
        output = error.localizedDescription
      }

      let finalExitCode = exitCode
      let finalOutput = output
      await MainActor.run {
        guard let supervisor else { return }
        supervisor.isConfiguringRunner = false
        if finalExitCode == 0 {
          supervisor.ensureHooksInstalled()
          supervisor.appendLog("setup", "Runner configured in \(ciHome)/gh-runner")
          supervisor.statusBanner = "Runner registered! Starting…"
          supervisor.refreshStatus()
          supervisor.startGitHubRunner()
        } else {
          supervisor.appendLog("setup", finalOutput, isError: true)
          supervisor.statusBanner = "Registration failed (exit \(finalExitCode)). Check Logs."
        }
      }
    }
  }

  // MARK: - Automatic Hooks & GC

  func ensureHooksInstalled() {
    let fm = FileManager.default
    guard fm.fileExists(atPath: ghRunnerDir) else { return }
    try? fm.createDirectory(atPath: hooksDir, withIntermediateDirectories: true)

    let jobStartedPath = (hooksDir as NSString).appendingPathComponent("job-started.sh")
    let jobCompletedPath = (hooksDir as NSString).appendingPathComponent("job-completed.sh")

    if !fm.fileExists(atPath: jobStartedPath) {
      let script = """
      #!/usr/bin/env bash
      set -euo pipefail
      if [[ "$(uname -s)" == "Darwin" ]]; then
        syspolicy_line="$(ps -axo pid,pcpu,rss,comm | awk '$4 == "/usr/libexec/syspolicyd" && !seen { seen=1; print $1, $2, $3 }')"
        if [[ -n "$syspolicy_line" ]]; then
          read -r sp_pid sp_cpu sp_rss_kb <<< "$syspolicy_line"
          sp_cpu_int="${sp_cpu%%.*}"
          sp_rss_mb=$(( sp_rss_kb / 1024 ))
          if (( sp_cpu_int >= 350 && sp_rss_mb >= 1500 )); then
            echo "::error::macOS syspolicyd (pid ${sp_pid}) is wedged (${sp_cpu}% CPU, ${sp_rss_mb} MB RAM)."
            exit 1
          fi
        fi
        for dir in "${GITHUB_WORKSPACE:-}" "\(config.ciHome)/cache/mabox"; do
          [[ -n "$dir" && -d "$dir" ]] && xattr -dr com.apple.quarantine "$dir" 2>/dev/null || true
        done
        find "${TMPDIR:-/tmp}" -maxdepth 1 -type d -name 't3code-desktop-mac-stage-*' -mmin +60 -exec rm -rf {} + 2>/dev/null || true
      fi
      """
      try? script.write(toFile: jobStartedPath, atomically: true, encoding: .utf8)
      try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: jobStartedPath)
    }

    if !fm.fileExists(atPath: jobCompletedPath) {
      let script = """
      #!/usr/bin/env bash
      set -euo pipefail
      find "${TMPDIR:-/tmp}" -maxdepth 1 -type d -name 't3code-desktop-mac-stage-*' -exec rm -rf {} + 2>/dev/null || true
      [[ -d "\(ghRunnerDir)/_diag" ]] && find "\(ghRunnerDir)/_diag" -type f -name '*.log' -mtime +3 -delete 2>/dev/null || true
      if [[ -d "\(config.ciHome)/cache/mabox" ]]; then
        while IFS= read -r old_dir; do
          [[ -n "$old_dir" ]] && rm -rf "$old_dir"
        done < <(ls -1dt "\(config.ciHome)/cache/mabox"/*/ 2>/dev/null | tail -n +3 || true)
      fi
      """
      try? script.write(toFile: jobCompletedPath, atomically: true, encoding: .utf8)
      try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: jobCompletedPath)
    }

    let envPath = (ghRunnerDir as NSString).appendingPathComponent(".env")
    var envText = (try? String(contentsOfFile: envPath, encoding: .utf8)) ?? ""
    if !envText.contains("ACTIONS_RUNNER_HOOK_JOB_STARTED=") {
      if !envText.isEmpty && !envText.hasSuffix("\n") { envText += "\n" }
      envText += "ACTIONS_RUNNER_HOOK_JOB_STARTED=\(jobStartedPath)\n"
    }
    if !envText.contains("ACTIONS_RUNNER_HOOK_JOB_COMPLETED=") {
      if !envText.isEmpty && !envText.hasSuffix("\n") { envText += "\n" }
      envText += "ACTIONS_RUNNER_HOOK_JOB_COMPLETED=\(jobCompletedPath)\n"
    }
    try? envText.write(toFile: envPath, atomically: true, encoding: .utf8)
  }

  func runGcNow() {
    guard !isRunningGc else { return }
    isRunningGc = true
    let ciHome = config.ciHome
    let runnerDir = ghRunnerDir

    Task.detached(priority: .utility) { [weak self] in
      let supervisor = self
      let fm = FileManager.default
      var stagingRemoved = 0
      var logsRemoved = 0
      var cachesRemoved = 0
      var freedBytes: UInt64 = 0

      // 1. Clean desktop staging temp dirs.
      let tmpDir = NSTemporaryDirectory()
      if let entries = try? fm.contentsOfDirectory(atPath: tmpDir) {
        for name in entries where name.hasPrefix("t3code-desktop-mac-stage-") {
          let full = (tmpDir as NSString).appendingPathComponent(name)
          freedBytes += Self.directorySize(atPath: full)
          if (try? fm.removeItem(atPath: full)) != nil {
            stagingRemoved += 1
          }
        }
      }

      // 2. Prune old logs (_diag > 3 days, mabox-ci logs > 7 days).
      let now = Date()
      for (dir, maxAgeDays) in [
        ((runnerDir as NSString).appendingPathComponent("_diag"), 3.0),
        ((ciHome as NSString).appendingPathComponent("logs"), 7.0),
      ] {
        let cutoff = now.addingTimeInterval(-maxAgeDays * 86_400)
        if let files = try? fm.contentsOfDirectory(atPath: dir) {
          for name in files where name.hasSuffix(".log") {
            let full = (dir as NSString).appendingPathComponent(name)
            if let attrs = try? fm.attributesOfItem(atPath: full),
               let mdate = attrs[.modificationDate] as? Date,
               mdate < cutoff
            {
              freedBytes += (attrs[.size] as? UInt64) ?? 0
              if (try? fm.removeItem(atPath: full)) != nil {
                logsRemoved += 1
              }
            }
          }
        }
      }

      // 3. Keep only 2 newest Mabox binary cache SHAs.
      let maboxCache = (ciHome as NSString).appendingPathComponent("cache/mabox")
      if let dirs = try? fm.contentsOfDirectory(atPath: maboxCache) {
        let dated: [(String, Date)] = dirs.compactMap { name in
          let full = (maboxCache as NSString).appendingPathComponent(name)
          var isDir: ObjCBool = false
          guard fm.fileExists(atPath: full, isDirectory: &isDir), isDir.boolValue else { return nil }
          let mdate = (try? fm.attributesOfItem(atPath: full)[.modificationDate] as? Date) ?? .distantPast
          return (full, mdate)
        }.sorted { $0.1 > $1.1 }

        for (stalePath, _) in dated.dropFirst(2) {
          freedBytes += Self.directorySize(atPath: stalePath)
          if (try? fm.removeItem(atPath: stalePath)) != nil {
            cachesRemoved += 1
          }
        }
      }

      // 4. Strip quarantine attributes from runner work & cache dirs.
      for dir in [maboxCache, (runnerDir as NSString).appendingPathComponent("_work")] where fm.fileExists(atPath: dir) {
        _ = Self.runSyncStatic("/usr/bin/xattr", ["-dr", "com.apple.quarantine", dir])
      }

      let report = GcReport(
        timestamp: Date(),
        stagingRemoved: stagingRemoved,
        logsRemoved: logsRemoved,
        cachesRemoved: cachesRemoved,
        freedMb: Double(freedBytes) / (1024.0 * 1024.0)
      )

      await MainActor.run {
        guard let supervisor else { return }
        supervisor.lastGcReport = report
        supervisor.isRunningGc = false
        supervisor.appendLog("gc", report.summary)
        supervisor.refreshStatus()
      }
    }
  }

  // MARK: - Health & Telemetry Polling

  private func startHealthTimer() {
    healthTimer?.invalidate()
    healthTimer = Timer.scheduledTimer(withTimeInterval: 5.0, repeats: true) { [weak self] _ in
      Task { @MainActor [weak self] in
        self?.refreshStatus()
      }
    }
  }

  func refreshStatus() {
    diskHealth = Self.probeDiskHealth(path: config.ciHome)
    ghRegistration = Self.readGitHubRunnerRegistration(runnerDir: ghRunnerDir)

    let psOutput = runSync("/bin/ps", ["-axo", "pid,pcpu,rss,args"])
    syspolicyd = Self.parseSyspolicydHealth(psOutput: psOutput)
    activeJobPid = Self.parsePid(in: psOutput, matching: "Runner.Worker")

    if let proc = ghProcess, proc.isRunning {
      ghRunnerState = .running(pid: proc.processIdentifier)
    } else if let extPid = Self.parsePid(in: psOutput, matching: "Runner.Listener") {
      ghRunnerState = .external(pid: extPid)
    } else if case .external = ghRunnerState {
      ghRunnerState = .stopped
    }

    if let proc = workerProcess, proc.isRunning {
      maboxWorkerState = .running(pid: proc.processIdentifier)
    } else if let extPid = Self.parsePid(in: psOutput, matching: "packages/mabox-ci/src/cli.ts") {
      maboxWorkerState = .external(pid: extPid)
    } else if case .external = maboxWorkerState {
      maboxWorkerState = .stopped
    }
  }

  // MARK: - Helpers

  private func buildRunnerEnvironment(includeDotEnv: Bool) -> [String: String] {
    var env = ProcessInfo.processInfo.environment
    let home = NSHomeDirectory()
    let extraPaths = [
      "\(home)/.vite-plus/bin",
      "\(home)/.local/bin",
      "\(home)/.cargo/bin",
      "\(home)/.local/share/pi-bot/node/bin",
      "/opt/homebrew/bin",
      "/usr/local/bin",
      "/usr/bin",
      "/bin",
      "/usr/sbin",
      "/sbin",
    ]
    env["HOME"] = home
    env["PATH"] = extraPaths.joined(separator: ":")
    env["MABOX_CI_HOME"] = config.ciHome
    env["CARGO_TARGET_DIR"] = (config.ciHome as NSString).appendingPathComponent("cache/cargo-target")
    env["MABOX_IOS_CACHE_DIR"] = (config.ciHome as NSString).appendingPathComponent("cache/ios")
    if FileManager.default.fileExists(atPath: "/Applications/Xcode.app/Contents/Developer") {
      env["DEVELOPER_DIR"] = "/Applications/Xcode.app/Contents/Developer"
    }

    if includeDotEnv {
      let dotEnvPath = (ghRunnerDir as NSString).appendingPathComponent(".env")
      if let content = try? String(contentsOfFile: dotEnvPath, encoding: .utf8) {
        for rawLine in content.components(separatedBy: .newlines) {
          let line = rawLine.trimmingCharacters(in: .whitespaces)
          guard !line.isEmpty, !line.hasPrefix("#"), let idx = line.firstIndex(of: "=") else { continue }
          let key = String(line[..<idx]).trimmingCharacters(in: .whitespaces)
          let val = String(line[line.index(after: idx)...]).trimmingCharacters(in: .whitespaces)
          if !key.isEmpty { env[key] = val }
        }
      }
    }
    return env
  }

  private func resolveNodeBinary() -> String? {
    let home = NSHomeDirectory()
    let candidates = [
      "\(home)/.vite-plus/bin/node",
      "\(home)/.local/bin/node",
      "\(home)/.local/share/pi-bot/node/bin/node",
      "/opt/homebrew/bin/node",
      "/usr/local/bin/node",
    ]
    return candidates.first { FileManager.default.isExecutableFile(atPath: $0) }
  }

  private func attachLogPipe(_ pipe: Pipe, source: String, isError: Bool) {
    pipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
      let data = handle.availableData
      if data.isEmpty {
        handle.readabilityHandler = nil
        return
      }
      if let text = String(data: data, encoding: .utf8) {
        Task { @MainActor [weak self] in
          self?.appendLog(source, text, isError: isError)
        }
      }
    }
  }

  private func detectExternalProcess(matching needle: String) -> Int32? {
    let psOutput = runSync("/bin/ps", ["-axo", "pid,args"])
    return Self.parsePid(in: psOutput, matching: needle)
  }

  private func runSync(_ path: String, _ args: [String]) -> String {
    Self.runSyncStatic(path, args)
  }

  nonisolated private static func runSyncStatic(_ path: String, _ args: [String]) -> String {
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: path)
    proc.arguments = args
    let pipe = Pipe()
    proc.standardOutput = pipe
    proc.standardError = FileHandle.nullDevice
    do {
      try proc.run()
      let data = pipe.fileHandleForReading.readDataToEndOfFile()
      proc.waitUntilExit()
      return String(data: data, encoding: .utf8) ?? ""
    } catch {
      return ""
    }
  }

  nonisolated private static func runShellSync(_ command: String, env: [String: String]) -> (exitCode: Int32, output: String) {
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/bin/bash")
    proc.arguments = ["-c", command]
    proc.environment = env
    let pipe = Pipe()
    proc.standardOutput = pipe
    proc.standardError = pipe
    do {
      try proc.run()
      let data = pipe.fileHandleForReading.readDataToEndOfFile()
      proc.waitUntilExit()
      return (proc.terminationStatus, String(data: data, encoding: .utf8) ?? "")
    } catch {
      return (1, error.localizedDescription)
    }
  }

  nonisolated private static func parsePid(in psOutput: String, matching needle: String) -> Int32? {
    for rawLine in psOutput.components(separatedBy: .newlines) {
      guard rawLine.contains(needle), !rawLine.contains("grep") else { continue }
      let parts = rawLine.trimmingCharacters(in: .whitespaces).split(separator: " ", maxSplits: 1)
      if let first = parts.first, let pid = Int32(first) {
        return pid
      }
    }
    return nil
  }

  nonisolated private static func parseSyspolicydHealth(psOutput: String) -> SyspolicydHealth? {
    for rawLine in psOutput.components(separatedBy: .newlines) {
      guard rawLine.contains("/usr/libexec/syspolicyd") else { continue }
      let parts = rawLine.trimmingCharacters(in: .whitespaces)
        .split(whereSeparator: { $0 == " " || $0 == "\t" })
      guard parts.count >= 3,
            let pid = Int32(parts[0]),
            let cpu = Double(parts[1]),
            let rssKb = Int(parts[2])
      else { continue }
      return SyspolicydHealth(pid: pid, cpuPercent: cpu, rssMb: rssKb / 1024)
    }
    return nil
  }

  nonisolated private static func probeDiskHealth(path: String) -> DiskHealth? {
    let probePath = FileManager.default.fileExists(atPath: path)
      ? path
      : (path as NSString).deletingLastPathComponent
    guard let attrs = try? FileManager.default.attributesOfFileSystem(forPath: probePath),
          let free = attrs[.systemFreeSize] as? NSNumber,
          let total = attrs[.systemSize] as? NSNumber
    else { return nil }
    let gb = 1024.0 * 1024.0 * 1024.0
    return DiskHealth(path: probePath, freeGb: free.doubleValue / gb, totalGb: total.doubleValue / gb)
  }

  nonisolated private static func readGitHubRunnerRegistration(runnerDir: String) -> GitHubRunnerRegistration {
    let runnerFile = (runnerDir as NSString).appendingPathComponent(".runner")
    guard let data = try? Data(contentsOf: URL(fileURLWithPath: runnerFile)),
          let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else {
      return GitHubRunnerRegistration(configured: false, runnerName: nil, repoOrOrgUrl: nil)
    }
    return GitHubRunnerRegistration(
      configured: true,
      runnerName: json["agentName"] as? String,
      repoOrOrgUrl: json["gitHubUrl"] as? String
    )
  }

  nonisolated private static func directorySize(atPath path: String) -> UInt64 {
    let fm = FileManager.default
    guard let enumerator = fm.enumerator(atPath: path) else { return 0 }
    var total: UInt64 = 0
    while let rel = enumerator.nextObject() as? String {
      let full = (path as NSString).appendingPathComponent(rel)
      if let size = (try? fm.attributesOfItem(atPath: full)[.size]) as? UInt64 {
        total += size
      }
    }
    return total
  }
}
