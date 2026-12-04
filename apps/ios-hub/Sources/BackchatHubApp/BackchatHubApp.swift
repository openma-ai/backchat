import SwiftUI
import UIKit

@main
struct BackchatHubApp: App {
  @StateObject private var store = HubStore()

  var body: some Scene {
    WindowGroup {
      RootTabView()
        .environmentObject(store)
        .task {
          await store.refreshStatus()
          store.connectLiveConsole()
        }
    }
  }
}

struct RootTabView: View {
  @EnvironmentObject private var store: HubStore
  @State private var showSettings = false

  var body: some View {
    TabView {
      SuperAgentView(showSettings: $showSettings)
        .tabItem {
          Label("SuperAgent", systemImage: "sparkles")
        }

      NodesView(showSettings: $showSettings)
        .tabItem {
          Label("Nodes", systemImage: "desktopcomputer")
        }

      ApprovalsView(showSettings: $showSettings)
        .tabItem {
          Label("Approvals", systemImage: "checkmark.shield")
        }
        .badge(store.approvals.count)
    }
    .sheet(isPresented: $showSettings) {
      HubSettingsSheet()
        .environmentObject(store)
    }
  }
}

struct SuperAgentView: View {
  @EnvironmentObject private var store: HubStore
  @Binding var showSettings: Bool
  @State private var draft = ""
  @State private var sending = false

  var body: some View {
    NavigationStack {
      VStack(spacing: 0) {
        if let err = store.errorMessage {
          ErrorBanner(message: err, onSettings: { showSettings = true })
        }

        ScrollViewReader { proxy in
          ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
              if store.history.isEmpty {
                ContentUnavailableView(
                  "SuperAgent Ready",
                  systemImage: "sparkles",
                  description: Text("Ask for status or dispatch plain-text instructions across your Backchat nodes.")
                )
                .padding(.top, 48)
              } else {
                ForEach(store.history) { msg in
                  SuperAgentBubble(message: msg)
                    .id(msg.id)
                }
              }
            }
            .padding()
          }
          .refreshable {
            await store.refreshStatus()
          }
          .onChange(of: store.history.count) { _, _ in
            if let lastId = store.history.last?.id {
              withAnimation { proxy.scrollTo(lastId, anchor: .bottom) }
            }
          }
        }

        Divider()

        HStack(spacing: 8) {
          TextField("Ask SuperAgent (e.g. status)…", text: $draft, axis: .vertical)
            .textFieldStyle(.roundedBorder)
            .lineLimit(1...4)
          Button {
            let text = draft
            draft = ""
            sending = true
            Task {
              await store.sendSuperAgentPrompt(text)
              sending = false
            }
          } label: {
            if sending {
              ProgressView()
            } else {
              Image(systemName: "arrow.up.circle.fill")
                .font(.title2)
            }
          }
          .disabled(sending || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .padding(.horizontal)
        .padding(.vertical, 10)
        .background(.bar)
      }
      .navigationTitle(store.hubName)
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .topBarLeading) {
          Button("Status") {
            Task { await store.sendSuperAgentPrompt("status") }
          }
          .font(.subheadline)
        }
        ToolbarItem(placement: .topBarTrailing) {
          Button {
            showSettings = true
          } label: {
            Image(systemName: store.isConnected ? "gearshape.fill" : "exclamationmark.triangle.fill")
          }
        }
      }
    }
  }
}

struct SuperAgentBubble: View {
  let message: SuperAgentMessage

  var body: some View {
    HStack {
      if message.role == "user" { Spacer(minLength: 32) }
      VStack(alignment: .leading, spacing: 6) {
        if let tools = message.toolCalls, !tools.isEmpty {
          ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
              ForEach(Array(tools.enumerated()), id: \.offset) { _, tc in
                Text("\(tc.name): \(tc.summary)")
                  .font(.caption2.monospaced())
                  .padding(.horizontal, 8)
                  .padding(.vertical, 3)
                  .background(.ultraThinMaterial, in: Capsule())
              }
            }
          }
        }
        Text(message.text)
          .font(.body)
          .textSelection(.enabled)
      }
      .padding(12)
      .background(
        message.role == "user" ? Color.accentColor.opacity(0.18) : Color(.secondarySystemBackground),
        in: RoundedRectangle(cornerRadius: 14, style: .continuous)
      )
      if message.role != "user" { Spacer(minLength: 24) }
    }
  }
}

struct NodesView: View {
  @EnvironmentObject private var store: HubStore
  @Binding var showSettings: Bool
  @State private var copied = false

  var body: some View {
    NavigationStack {
      List {
        if let err = store.errorMessage {
          Section {
            ErrorBanner(message: err, onSettings: { showSettings = true })
          }
        }

        Section("Pair New Backchat Node") {
          VStack(alignment: .leading, spacing: 10) {
            Text("Single-use 96-bit pairing code (120s TTL). Issues a revocable per-node token.")
              .font(.caption)
              .foregroundStyle(.secondary)

            if let pair = store.activePairingCode {
              VStack(alignment: .leading, spacing: 6) {
                Text(pair.code)
                  .font(.system(.callout, design: .monospaced).weight(.semibold))
                  .textSelection(.enabled)
                HStack {
                  Button(copied ? "Copied!" : "Copy Code") {
                    UIPasteboard.general.string = pair.code
                    copied = true
                    Task {
                      try? await Task.sleep(nanoseconds: 1_500_000_000)
                      copied = false
                    }
                  }
                  .buttonStyle(.borderedProminent)
                  .controlSize(.small)

                  Button("Cancel", role: .destructive) {
                    Task { await store.cancelPairingCode() }
                  }
                  .buttonStyle(.bordered)
                  .controlSize(.small)
                }
              }
              .padding(10)
              .frame(maxWidth: .infinity, alignment: .leading)
              .background(Color(.tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 10))
            } else {
              Button {
                Task { await store.generatePairingCode(ttlSeconds: 120) }
              } label: {
                Label("Generate Pairing Code", systemImage: "key.fill")
              }
              .buttonStyle(.borderedProminent)
              .controlSize(.small)
            }
          }
          .padding(.vertical, 4)
        }

        Section("Online Nodes (\(store.nodes.count))") {
          if store.nodes.isEmpty {
            Text("No Backchat nodes connected yet.")
              .foregroundStyle(.secondary)
          } else {
            ForEach(store.nodes) { node in
              NavigationLink {
                NodeThreadsView(node: node)
                  .environmentObject(store)
              } label: {
                VStack(alignment: .leading, spacing: 4) {
                  HStack {
                    Text(node.label).font(.headline)
                    Spacer()
                    Text(node.egressLevel)
                      .font(.caption2.monospaced())
                      .padding(.horizontal, 6)
                      .padding(.vertical, 2)
                      .background(Color.green.opacity(0.15), in: Capsule())
                  }
                  Text("\(node.platform) · \(node.accessMode)\(node.maboxAvailable ? " · Mabox VM" : "")")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
              }
            }
          }
        }

        Section("Paired Nodes (\(store.pairedNodes.count))") {
          if store.pairedNodes.isEmpty {
            Text("No paired nodes recorded.")
              .foregroundStyle(.secondary)
          } else {
            ForEach(store.pairedNodes) { pn in
              HStack {
                VStack(alignment: .leading, spacing: 2) {
                  HStack(spacing: 6) {
                    Circle()
                      .fill(pn.online ? Color.green : Color.secondary.opacity(0.4))
                      .frame(width: 8, height: 8)
                    Text(pn.label).font(.subheadline.weight(.medium))
                  }
                  Text("\(pn.nodeId) · \(pn.platform)")
                    .font(.caption2.monospaced())
                    .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Revoke", role: .destructive) {
                  Task { await store.revokeNode(pn.nodeId) }
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
              }
            }
          }
        }
      }
      .refreshable { await store.refreshStatus() }
      .navigationTitle("Nodes")
      .toolbar {
        ToolbarItem(placement: .topBarTrailing) {
          Button { showSettings = true } label: { Image(systemName: "gearshape") }
        }
      }
    }
  }
}

struct NodeThreadsView: View {
  @EnvironmentObject private var store: HubStore
  let node: HubNodeMeta
  @State private var threads: [HubThreadSummary] = []
  @State private var loading = true
  @State private var loadError: String?

  var body: some View {
    List {
      if let err = loadError {
        Text(err).foregroundStyle(.red)
      } else if loading {
        ProgressView("Loading threads…")
      } else if threads.isEmpty {
        Text("No active threads on \(node.label).")
          .foregroundStyle(.secondary)
      } else {
        ForEach(threads) { thread in
          NavigationLink {
            ThreadDetailView(nodeId: node.nodeId, thread: thread)
              .environmentObject(store)
          } label: {
            VStack(alignment: .leading, spacing: 4) {
              Text(thread.title.isEmpty ? thread.id : thread.title)
                .font(.subheadline.weight(.medium))
              HStack(spacing: 8) {
                Text(thread.status).font(.caption2.monospaced())
                if thread.isMabox {
                  Text("Mabox VM").font(.caption2).foregroundStyle(.green)
                }
              }
              .foregroundStyle(.secondary)
            }
          }
        }
      }
    }
    .navigationTitle(node.label)
    .task { await reload() }
    .refreshable { await reload() }
  }

  private func reload() async {
    loading = true
    defer { loading = false }
    do {
      threads = try await store.listThreads(nodeId: node.nodeId)
      loadError = nil
    } catch {
      loadError = error.localizedDescription
    }
  }
}

struct ThreadDetailView: View {
  @EnvironmentObject private var store: HubStore
  let nodeId: String
  let thread: HubThreadSummary
  @State private var messages: [HubThreadMessage] = []
  @State private var draft = ""
  @State private var sending = false
  @State private var errText: String?

  var body: some View {
    VStack(spacing: 0) {
      if let err = errText {
        Text(err)
          .font(.caption)
          .foregroundStyle(.red)
          .padding(8)
      }
      ScrollView {
        LazyVStack(alignment: .leading, spacing: 10) {
          ForEach(messages) { msg in
            VStack(alignment: .leading, spacing: 4) {
              Text(msg.role.uppercased())
                .font(.caption2.monospaced().weight(.semibold))
                .foregroundStyle(.secondary)
              Text(msg.text)
                .font(.callout)
                .textSelection(.enabled)
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 10))
          }
        }
        .padding()
      }
      .refreshable { await reload() }

      Divider()

      HStack(spacing: 8) {
        TextField("Send plain-text message…", text: $draft, axis: .vertical)
          .textFieldStyle(.roundedBorder)
          .lineLimit(1...4)
        Button {
          let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
          guard !text.isEmpty else { return }
          draft = ""
          sending = true
          Task {
            defer { sending = false }
            do {
              try await store.sendThreadMessage(nodeId: nodeId, threadId: thread.id, message: text)
              await reload()
            } catch {
              errText = error.localizedDescription
            }
          }
        } label: {
          if sending {
            ProgressView()
          } else {
            Image(systemName: "paperplane.fill")
          }
        }
        .disabled(sending || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
      }
      .padding(.horizontal)
      .padding(.vertical, 10)
      .background(.bar)
    }
    .navigationTitle(thread.title.isEmpty ? thread.id : thread.title)
    .navigationBarTitleDisplayMode(.inline)
    .toolbar {
      ToolbarItem(placement: .topBarTrailing) {
        Button("Stop", role: .destructive) {
          Task {
            try? await store.interruptThread(nodeId: nodeId, threadId: thread.id)
            await reload()
          }
        }
      }
    }
    .task { await reload() }
  }

  private func reload() async {
    do {
      let detail = try await store.readThread(nodeId: nodeId, threadId: thread.id)
      messages = detail.messages
      errText = nil
    } catch {
      errText = error.localizedDescription
    }
  }
}

struct ApprovalsView: View {
  @EnvironmentObject private var store: HubStore
  @Binding var showSettings: Bool

  var body: some View {
    NavigationStack {
      List {
        if store.approvals.isEmpty {
          ContentUnavailableView(
            "No Pending Approvals",
            systemImage: "checkmark.shield",
            description: Text("Cross-node approval prompts will appear here in real time.")
          )
        } else {
          ForEach(store.approvals) { item in
            VStack(alignment: .leading, spacing: 8) {
              HStack {
                Text(item.threadTitle).font(.headline)
                Spacer()
                Text(item.nodeLabel)
                  .font(.caption2.monospaced())
                  .foregroundStyle(.secondary)
              }
              Text(item.summary).font(.subheadline)
              HStack(spacing: 8) {
                let choices = item.options.isEmpty ? ["Approve", "Decline"] : item.options
                ForEach(choices, id: \.self) { opt in
                  Button(opt) {
                    Task { await store.respondApproval(item: item, answer: opt) }
                  }
                  .buttonStyle(.borderedProminent)
                  .controlSize(.small)
                }
              }
            }
            .padding(.vertical, 4)
          }
        }
      }
      .refreshable { await store.refreshStatus() }
      .navigationTitle("Approvals")
      .toolbar {
        ToolbarItem(placement: .topBarTrailing) {
          Button { showSettings = true } label: { Image(systemName: "gearshape") }
        }
      }
    }
  }
}

struct ErrorBanner: View {
  let message: String
  let onSettings: () -> Void

  var body: some View {
    HStack(spacing: 8) {
      Image(systemName: "exclamationmark.triangle.fill")
        .foregroundStyle(.orange)
      Text(message)
        .font(.caption)
        .lineLimit(2)
      Spacer()
      Button("Setup", action: onSettings)
        .font(.caption.weight(.semibold))
    }
    .padding(10)
    .background(Color.orange.opacity(0.14), in: RoundedRectangle(cornerRadius: 10))
    .padding(.horizontal)
    .padding(.top, 8)
  }
}

struct HubSettingsSheet: View {
  @EnvironmentObject private var store: HubStore
  @Environment(\.dismiss) private var dismiss
  @State private var urlDraft = ""
  @State private var tokenDraft = ""

  var body: some View {
    NavigationStack {
      Form {
        Section("Swappable Control Hub") {
          TextField("Hub URL", text: $urlDraft)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .keyboardType(.URL)
          SecureField("Admin Token (stored in iOS Keychain)", text: $tokenDraft)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
        }
        Section {
          Text("Credentials are stored locally in this device's Keychain only and never synced.")
            .font(.caption)
            .foregroundStyle(.secondary)
        }
      }
      .navigationTitle("Control Hub")
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Cancel") { dismiss() }
        }
        ToolbarItem(placement: .confirmationAction) {
          Button("Save") {
            store.saveCredentials(url: urlDraft, token: tokenDraft)
            dismiss()
          }
        }
      }
      .onAppear {
        urlDraft = store.hubURL
        tokenDraft = store.adminToken
      }
    }
  }
}
