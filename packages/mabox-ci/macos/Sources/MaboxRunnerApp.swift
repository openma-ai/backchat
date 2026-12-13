import AppKit
import SwiftUI

final class MaboxRunnerAppDelegate: NSObject, NSApplicationDelegate {
  weak var supervisor: RunnerSupervisor?

  func applicationWillTerminate(_ notification: Notification) {
    MainActor.assumeIsolated {
      supervisor?.terminateManagedProcessesForQuit()
    }
  }
}

@main
struct MaboxRunnerApp: App {
  @NSApplicationDelegateAdaptor(MaboxRunnerAppDelegate.self) private var appDelegate
  @StateObject private var supervisor = RunnerSupervisor()

  var body: some Scene {
    MenuBarExtra {
      MenuBarPopoverView(supervisor: supervisor)
        .onAppear {
          appDelegate.supervisor = supervisor
          supervisor.refreshStatus()
        }
    } label: {
      Image(systemName: supervisor.menuBarIconName)
        .accessibilityLabel("Mabox Runner")
    }
    .menuBarExtraStyle(.window)

    Window("Mabox Runner", id: "settings") {
      SettingsWindowView(supervisor: supervisor)
        .onAppear {
          appDelegate.supervisor = supervisor
        }
    }
    .defaultSize(width: 580, height: 470)
    .windowResizability(.contentMinSize)
  }
}

// MARK: - Menu Bar Popover

struct MenuBarPopoverView: View {
  @ObservedObject var supervisor: RunnerSupervisor
  @Environment(\.openWindow) private var openWindow

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      headerRow

      if supervisor.syspolicyd?.isWedged == true, let sp = supervisor.syspolicyd {
        warningCallout(
          title: "macOS syspolicyd is wedged",
          detail: "PID \(sp.pid) at \(Int(sp.cpuPercent))% CPU / \(sp.rssMb) MB RAM. Run `sudo kill -9 \(sp.pid)` to recover.",
          actionTitle: "Copy Fix Command"
        ) {
          NSPasteboard.general.clearContents()
          NSPasteboard.general.setString("sudo kill -9 \(sp.pid)", forType: .string)
        }
      } else if supervisor.hasExternalRunnerConflict {
        warningCallout(
          title: "External runner running outside app",
          detail: "Adopt it into Mabox Runner.app so CI jobs inherit Developer Tools authorization.",
          actionTitle: "Take Over Now"
        ) {
          supervisor.adoptExternalRunners()
        }
      }

      metricsGrid
      servicesCard
      actionsRow

      if let gc = supervisor.lastGcReport {
        Text("Last GC: \(gc.summary)")
          .font(.caption2)
          .foregroundStyle(.secondary)
          .lineLimit(1)
      }

      Divider()

      footerRow
    }
    .padding(14)
    .frame(width: 344)
  }

  private var headerRow: some View {
    HStack(alignment: .center, spacing: 10) {
      Image(systemName: supervisor.menuBarIconName)
        .font(.title2)
        .foregroundStyle(statusColor)
        .frame(width: 28, height: 28)

      VStack(alignment: .leading, spacing: 2) {
        Text("Mabox Runner")
          .font(.headline)
        Text(supervisor.ghRegistration.runnerName ?? supervisor.config.workerName)
          .font(.caption)
          .foregroundStyle(.secondary)
          .lineLimit(1)
      }

      Spacer()

      HStack(spacing: 5) {
        Circle()
          .fill(statusColor)
          .frame(width: 7, height: 7)
        Text(supervisor.overallStatusTitle)
          .font(.caption.weight(.medium))
      }
      .padding(.horizontal, 8)
      .padding(.vertical, 4)
      .background(.quaternary.opacity(0.6), in: Capsule())
    }
  }

  private var statusColor: Color {
    switch supervisor.overallSeverity {
    case "warning": return .red
    case "busy": return .blue
    case "online": return .green
    default: return .secondary
    }
  }

  private var metricsGrid: some View {
    HStack(spacing: 8) {
      metricTile(
        title: "Disk Free",
        value: supervisor.diskHealth.map { String(format: "%.0f GB", $0.freeGb) } ?? "—",
        tint: supervisor.diskHealth?.isCritical == true
          ? .red
          : (supervisor.diskHealth?.isLow == true ? .orange : .primary)
      )

      metricTile(
        title: "syspolicyd",
        value: supervisor.syspolicyd.map {
          String(format: "%.0f%% · %dM", $0.cpuPercent, $0.rssMb)
        } ?? "OK",
        tint: supervisor.syspolicyd?.isWedged == true
          ? .red
          : (supervisor.syspolicyd?.isElevated == true ? .orange : .green)
      )

      metricTile(
        title: "Job",
        value: supervisor.activeJobPid.map { "PID \($0)" } ?? "Idle",
        tint: supervisor.activeJobPid != nil ? .blue : .secondary
      )
    }
  }

  private func metricTile(title: String, value: String, tint: Color) -> some View {
    VStack(alignment: .leading, spacing: 3) {
      Text(title)
        .font(.caption2)
        .foregroundStyle(.secondary)
      Text(value)
        .font(.system(.caption, design: .monospaced).weight(.semibold))
        .foregroundStyle(tint)
        .lineLimit(1)
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .padding(8)
    .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 8))
  }

  private var servicesCard: some View {
    VStack(spacing: 6) {
      serviceRow(
        title: "GitHub Actions",
        subtitle: supervisor.ghRunnerState.label,
        isRunning: supervisor.ghRunnerState.isActive,
        onToggle: {
          if supervisor.ghRunnerState.isActive {
            supervisor.stopGitHubRunner()
          } else {
            supervisor.startGitHubRunner()
          }
        }
      )
      if !supervisor.config.maboxCliPath.isEmpty {
        Divider()
        serviceRow(
          title: "Mabox CI Worker",
          subtitle: supervisor.maboxWorkerState.label,
          isRunning: supervisor.maboxWorkerState.isActive,
          onToggle: {
            if supervisor.maboxWorkerState.isActive {
              supervisor.stopMaboxWorker()
            } else {
              supervisor.startMaboxWorker()
            }
          }
        )
      }
    }
    .padding(10)
    .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 9))
  }

  private func serviceRow(
    title: String,
    subtitle: String,
    isRunning: Bool,
    onToggle: @escaping () -> Void
  ) -> some View {
    HStack {
      VStack(alignment: .leading, spacing: 1) {
        Text(title)
          .font(.subheadline.weight(.medium))
        Text(subtitle)
          .font(.caption2)
          .foregroundStyle(.secondary)
      }
      Spacer()
      Button(isRunning ? "Stop" : "Start", action: onToggle)
        .buttonStyle(.bordered)
        .controlSize(.small)
    }
  }

  private var actionsRow: some View {
    HStack(spacing: 8) {
      Button {
        supervisor.runGcNow()
      } label: {
        Label(supervisor.isRunningGc ? "Cleaning…" : "Run GC", systemImage: "trash")
          .frame(maxWidth: .infinity)
      }
      .buttonStyle(.bordered)
      .controlSize(.small)
      .disabled(supervisor.isRunningGc)

      Button {
        supervisor.openDeveloperToolsSettings()
      } label: {
        Label("Dev Tools", systemImage: "checkmark.shield")
          .frame(maxWidth: .infinity)
      }
      .buttonStyle(.bordered)
      .controlSize(.small)
    }
  }

  private var footerRow: some View {
    HStack {
      Button {
        openWindow(id: "settings")
        NSApp.activate(ignoringOtherApps: true)
      } label: {
        Label("Setup & Logs…", systemImage: "gearshape")
      }
      .buttonStyle(.plain)
      .font(.caption)

      Spacer()

      Toggle("Login", isOn: Binding(
        get: { supervisor.launchAtLoginEnabled },
        set: { supervisor.setLaunchAtLogin($0) }
      ))
      .toggleStyle(.checkbox)
      .font(.caption)

      Spacer()

      Button("Quit") {
        supervisor.terminateManagedProcessesForQuit()
        NSApp.terminate(nil)
      }
      .buttonStyle(.plain)
      .font(.caption)
      .foregroundStyle(.secondary)
    }
  }

  private func warningCallout(
    title: String,
    detail: String,
    actionTitle: String,
    action: @escaping () -> Void
  ) -> some View {
    VStack(alignment: .leading, spacing: 6) {
      HStack(spacing: 6) {
        Image(systemName: "exclamationmark.triangle.fill")
          .foregroundStyle(.orange)
        Text(title)
          .font(.caption.weight(.semibold))
      }
      Text(detail)
        .font(.caption2)
        .foregroundStyle(.secondary)
      Button(actionTitle, action: action)
        .buttonStyle(.borderedProminent)
        .controlSize(.mini)
    }
    .padding(9)
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
  }
}

// MARK: - Setup, Permissions & Logs Window

struct SettingsWindowView: View {
  @ObservedObject var supervisor: RunnerSupervisor
  @State private var selectedTab = 0

  var body: some View {
    TabView(selection: $selectedTab) {
      SetupTabView(supervisor: supervisor)
        .tabItem { Label("Setup", systemImage: "slider.horizontal.3") }
        .tag(0)

      PermissionsTabView(supervisor: supervisor)
        .tabItem { Label("macOS Permissions", systemImage: "checkmark.shield") }
        .tag(1)

      LogsTabView(supervisor: supervisor)
        .tabItem { Label("Logs", systemImage: "terminal") }
        .tag(2)
    }
    .padding(16)
  }
}

struct SetupTabView: View {
  @ObservedObject var supervisor: RunnerSupervisor
  @State private var draft: RunnerAppConfig
  @State private var repoUrl = "https://github.com/openma-ai/backchat"
  @State private var ghToken = ""
  @State private var ghRunnerName = ""
  @State private var ghLabels = "self-hosted,macOS,ARM64,mabox-m6"
  @State private var workerToken = ""

  init(supervisor: RunnerSupervisor) {
    self.supervisor = supervisor
    _draft = State(initialValue: supervisor.config)
  }

  var body: some View {
    Form {
      Section("Storage & Behavior") {
        HStack {
          TextField("CI Home", text: $draft.ciHome)
          Button("Choose…") {
            let panel = NSOpenPanel()
            panel.canChooseFiles = false
            panel.canChooseDirectories = true
            panel.canCreateDirectories = true
            if panel.runModal() == .OK, let url = panel.url {
              draft.ciHome = url.path
            }
          }
        }
        Toggle("Auto-start runners when app launches", isOn: $draft.autoStartOnLaunch)
        Toggle("Launch Mabox Runner at macOS login", isOn: Binding(
          get: { supervisor.launchAtLoginEnabled },
          set: { supervisor.setLaunchAtLogin($0) }
        ))
      }

      Section("GitHub Actions Runner") {
        if supervisor.ghRegistration.configured {
          LabeledContent("Status") {
            Text("Registered (\(supervisor.ghRegistration.runnerName ?? "unnamed"))")
              .foregroundStyle(.green)
          }
          if let url = supervisor.ghRegistration.repoOrOrgUrl {
            LabeledContent("Target") { Text(url).foregroundStyle(.secondary) }
          }
        }
        TextField("Repo / Org URL", text: $repoUrl)
        SecureField("Registration Token (from GitHub Settings → Actions → Runners)", text: $ghToken)
        TextField("Runner Name", text: $ghRunnerName)
        TextField("Labels (comma-separated)", text: $ghLabels)
        HStack {
          Button(supervisor.isConfiguringRunner ? "Configuring…" : "Register / Re-register Runner") {
            supervisor.saveConfig(draft)
            supervisor.configureGitHubRunner(
              repoUrl: repoUrl,
              token: ghToken,
              runnerName: ghRunnerName.isEmpty ? draft.workerName : ghRunnerName,
              labels: ghLabels
            )
            ghToken = ""
          }
          .disabled(supervisor.isConfiguringRunner || ghToken.trimmingCharacters(in: .whitespaces).isEmpty)

          if let banner = supervisor.statusBanner {
            Text(banner)
              .font(.caption)
              .foregroundStyle(.secondary)
          }
        }
      }

      Section("Mabox CI Worker (Optional)") {
        Toggle("Enable Mabox CI Worker", isOn: $draft.enableMaboxWorker)
        TextField("Control URL", text: $draft.controlUrl)
        TextField("Worker Name", text: $draft.workerName)
        TextField("mabox-ci cli.ts Path", text: $draft.maboxCliPath)
        SecureField("Worker Token (saved to ~/.mabox/ci-worker-token)", text: $workerToken)
      }

      HStack {
        Spacer()
        Button("Save Settings") {
          supervisor.saveConfig(draft)
          if !workerToken.trimmingCharacters(in: .whitespaces).isEmpty {
            supervisor.saveMaboxWorkerToken(workerToken)
            workerToken = ""
          }
        }
        .buttonStyle(.borderedProminent)
      }
    }
    .formStyle(.grouped)
    .onAppear {
      draft = supervisor.config
      if ghRunnerName.isEmpty {
        ghRunnerName = supervisor.ghRegistration.runnerName ?? supervisor.config.workerName
      }
      if let url = supervisor.ghRegistration.repoOrOrgUrl, !url.isEmpty {
        repoUrl = url
      }
    }
  }
}

struct PermissionsTabView: View {
  @ObservedObject var supervisor: RunnerSupervisor

  var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      Text("Prevent macOS syspolicyd / Gatekeeper Slowdowns")
        .font(.headline)

      Text(
        "macOS scans unsigned build artifacts with XProtect YARA unless the runner app is authorized under Developer Tools. Because Mabox Runner is a real .app bundle, every build job it spawns inherits this authorization."
      )
      .font(.callout)
      .foregroundStyle(.secondary)

      VStack(alignment: .leading, spacing: 10) {
        stepRow(
          number: "1",
          title: "Open Privacy & Security → Developer Tools",
          detail: "Click '+' and select Mabox Runner.app from Applications.",
          buttonTitle: "Open Developer Tools"
        ) {
          supervisor.openDeveloperToolsSettings()
        }

        stepRow(
          number: "2",
          title: "Take over any external shell / LaunchAgent runners",
          detail: "Ensures Runner.Listener and mabox-ci run as direct children of Mabox Runner.app.",
          buttonTitle: "Adopt & Restart Runners"
        ) {
          supervisor.adoptExternalRunners()
        }

        stepRow(
          number: "3",
          title: "Automatic Quarantine Cleanup & Post-Job GC",
          detail: "Installed automatically in \(supervisor.hooksDir)/job-{started,completed}.sh.",
          buttonTitle: "Reveal CI Home"
        ) {
          supervisor.ensureHooksInstalled()
          supervisor.revealCiHomeInFinder()
        }
      }

      Spacer()
    }
    .padding(8)
  }

  private func stepRow(
    number: String,
    title: String,
    detail: String,
    buttonTitle: String,
    action: @escaping () -> Void
  ) -> some View {
    HStack(alignment: .top, spacing: 10) {
      Text(number)
        .font(.caption.bold())
        .frame(width: 22, height: 22)
        .background(.tint.opacity(0.18), in: Circle())
      VStack(alignment: .leading, spacing: 2) {
        Text(title).font(.subheadline.weight(.medium))
        Text(detail).font(.caption).foregroundStyle(.secondary)
      }
      Spacer()
      Button(buttonTitle, action: action)
        .buttonStyle(.bordered)
        .controlSize(.small)
    }
    .padding(10)
    .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
  }
}

struct LogsTabView: View {
  @ObservedObject var supervisor: RunnerSupervisor

  var body: some View {
    VStack(spacing: 8) {
      HStack {
        Text("Recent Runner Activity (\(supervisor.logs.count))")
          .font(.subheadline.weight(.medium))
        Spacer()
        Button("Reveal CI Home") { supervisor.revealCiHomeInFinder() }
          .controlSize(.small)
        Button("Clear") { supervisor.logs.removeAll() }
          .controlSize(.small)
      }

      ScrollView {
        LazyVStack(alignment: .leading, spacing: 3) {
          ForEach(supervisor.logs) { entry in
            HStack(alignment: .top, spacing: 6) {
              Text(entry.timestamp, style: .time)
                .foregroundStyle(.secondary)
              Text("[\(entry.source)]")
                .foregroundStyle(entry.isError ? .red : .accentColor)
              Text(entry.message)
                .foregroundStyle(entry.isError ? .red : .primary)
                .textSelection(.enabled)
            }
            .font(.system(.caption2, design: .monospaced))
          }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
      }
      .background(.black.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }
  }
}
