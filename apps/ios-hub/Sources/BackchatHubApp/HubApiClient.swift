import Foundation

struct HubNodeMeta: Codable, Identifiable, Equatable {
  let nodeId: String
  let label: String
  let platform: String
  let egressLevel: String
  let accessMode: String
  let dlpEnabled: Bool
  let maboxAvailable: Bool

  var id: String { nodeId }
}

struct PairedNodeItem: Codable, Identifiable, Equatable {
  let nodeId: String
  let label: String
  let platform: String
  let createdAtMs: Double
  let expiresAtMs: Double
  let lastSeenAtMs: Double?
  let online: Bool

  var id: String { nodeId }
}

struct PairingCodeResult: Codable, Equatable {
  let id: String
  let code: String
  let label: String?
  let createdAtMs: Double
  let expiresAtMs: Double
}

struct ApprovalItem: Codable, Identifiable, Equatable {
  let id: String
  let nodeId: String
  let nodeLabel: String
  let threadId: String
  let threadTitle: String
  let requestId: String
  let summary: String
  let options: [String]
  let timestampMs: Double
}

struct SuperAgentToolCall: Codable, Equatable {
  let name: String
  let summary: String
}

struct SuperAgentMessage: Codable, Identifiable, Equatable {
  let id: String
  let role: String
  let text: String
  let toolCalls: [SuperAgentToolCall]?
  let timestampMs: Double
}

struct HubStatusSnapshot: Codable {
  let hubName: String
  let nodes: [HubNodeMeta]
  let pairedNodes: [PairedNodeItem]?
  let approvals: [ApprovalItem]
  let history: [SuperAgentMessage]
}

struct HubThreadSummary: Codable, Identifiable, Equatable {
  let id: String
  let projectId: String
  let title: String
  let status: String
  let updatedAt: String
  let pendingRequestCount: Int
  let isMabox: Bool
}

struct HubThreadMessage: Codable, Identifiable, Equatable {
  let id: String
  let role: String
  let text: String
  let createdAt: String
}

struct HubThreadsListPayload: Codable {
  let threads: [HubThreadSummary]
}

struct HubThreadReadPayload: Codable {
  let thread: HubThreadSummary
  let messages: [HubThreadMessage]
}

struct HubRpcEnvelope<T: Codable>: Codable {
  let result: T
  let redactionCount: Int?
}

struct HubErrorPayload: Codable {
  let error: String?
}

enum HubApiError: LocalizedError {
  case invalidURL
  case unauthorized
  case serverError(String)

  var errorDescription: String? {
    switch self {
    case .invalidURL:
      return "Invalid Control Hub URL."
    case .unauthorized:
      return "Unauthorized. Set your Hub Admin Token in Settings."
    case .serverError(let message):
      return message
    }
  }
}

@MainActor
final class HubStore: ObservableObject {
  static let defaultHubURL = "https://api.backchat.openma.dev"

  @Published var hubURL: String
  @Published var adminToken: String
  @Published var hubName: String = "Backchat Control Hub"
  @Published var isConnected: Bool = false
  @Published var isLoading: Bool = false
  @Published var errorMessage: String?

  @Published var nodes: [HubNodeMeta] = []
  @Published var pairedNodes: [PairedNodeItem] = []
  @Published var approvals: [ApprovalItem] = []
  @Published var history: [SuperAgentMessage] = []
  @Published var activePairingCode: PairingCodeResult?

  private var wsTask: URLSessionWebSocketTask?
  private var wsLoopTask: Task<Void, Never>?

  init() {
    self.hubURL = KeychainStore.read(account: "hub_url") ?? Self.defaultHubURL
    self.adminToken = KeychainStore.read(account: "admin_token") ?? ""
  }

  func saveCredentials(url: String, token: String) {
    let cleanedURL = url.trimmingCharacters(in: .whitespacesAndNewlines)
      .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    let cleanedToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
    self.hubURL = cleanedURL.isEmpty ? Self.defaultHubURL : cleanedURL
    self.adminToken = cleanedToken
    KeychainStore.save(self.hubURL, account: "hub_url")
    if cleanedToken.isEmpty {
      KeychainStore.delete(account: "admin_token")
    } else {
      KeychainStore.save(cleanedToken, account: "admin_token")
    }
    Task {
      await refreshStatus()
      connectLiveConsole()
    }
  }

  func refreshStatus() async {
    isLoading = true
    defer { isLoading = false }
    do {
      let snapshot: HubStatusSnapshot = try await requestJSON(path: "/api/status", method: "GET")
      hubName = snapshot.hubName
      nodes = snapshot.nodes
      pairedNodes = snapshot.pairedNodes ?? []
      approvals = snapshot.approvals
      history = snapshot.history
      isConnected = true
      errorMessage = nil
    } catch {
      isConnected = false
      errorMessage = error.localizedDescription
    }
  }

  func sendSuperAgentPrompt(_ prompt: String) async {
    let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return }
    do {
      let body = try JSONSerialization.data(withJSONObject: ["prompt": trimmed])
      let _: Data = try await requestRaw(path: "/api/superagent/chat", method: "POST", body: body)
      await refreshStatus()
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  func generatePairingCode(ttlSeconds: Int = 120) async {
    do {
      let body = try JSONSerialization.data(withJSONObject: ["ttlSeconds": ttlSeconds])
      let created: PairingCodeResult = try await requestJSON(
        path: "/api/pair/create",
        method: "POST",
        body: body
      )
      activePairingCode = created
      errorMessage = nil
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  func cancelPairingCode() async {
    do {
      let body = Data("{}".utf8)
      let _: Data = try await requestRaw(path: "/api/pair/cancel", method: "POST", body: body)
      activePairingCode = nil
      await refreshStatus()
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  func revokeNode(_ nodeId: String) async {
    do {
      let encoded = nodeId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? nodeId
      let body = try JSONSerialization.data(withJSONObject: ["reason": "Revoked from iOS Hub"])
      let _: Data = try await requestRaw(
        path: "/api/nodes/\(encoded)/revoke",
        method: "POST",
        body: body
      )
      await refreshStatus()
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  func listThreads(nodeId: String) async throws -> [HubThreadSummary] {
    let encoded = nodeId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? nodeId
    let body = try JSONSerialization.data(withJSONObject: [
      "method": "threads.list",
      "params": ["limit": 20],
    ])
    let envelope: HubRpcEnvelope<HubThreadsListPayload> = try await requestJSON(
      path: "/api/nodes/\(encoded)/rpc",
      method: "POST",
      body: body
    )
    return envelope.result.threads
  }

  func readThread(nodeId: String, threadId: String) async throws -> HubThreadReadPayload {
    let encoded = nodeId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? nodeId
    let body = try JSONSerialization.data(withJSONObject: [
      "method": "threads.read",
      "params": ["threadId": threadId, "limit": 25],
    ])
    let envelope: HubRpcEnvelope<HubThreadReadPayload> = try await requestJSON(
      path: "/api/nodes/\(encoded)/rpc",
      method: "POST",
      body: body
    )
    return envelope.result
  }

  func sendThreadMessage(nodeId: String, threadId: String, message: String) async throws {
    let encoded = nodeId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? nodeId
    let body = try JSONSerialization.data(withJSONObject: [
      "method": "threads.send",
      "params": ["threadId": threadId, "message": message],
    ])
    let _: Data = try await requestRaw(
      path: "/api/nodes/\(encoded)/rpc",
      method: "POST",
      body: body
    )
  }

  func interruptThread(nodeId: String, threadId: String) async throws {
    let encoded = nodeId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? nodeId
    let body = try JSONSerialization.data(withJSONObject: [
      "method": "threads.interrupt",
      "params": ["threadId": threadId],
    ])
    let _: Data = try await requestRaw(
      path: "/api/nodes/\(encoded)/rpc",
      method: "POST",
      body: body
    )
  }

  func respondApproval(item: ApprovalItem, answer: String) async {
    do {
      let encoded =
        item.nodeId.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? item.nodeId
      let body = try JSONSerialization.data(withJSONObject: [
        "method": "pendingRequests.respond",
        "params": [
          "threadId": item.threadId,
          "requestId": item.requestId,
          "answer": answer,
        ],
      ])
      let _: Data = try await requestRaw(
        path: "/api/nodes/\(encoded)/rpc",
        method: "POST",
        body: body
      )
      await refreshStatus()
    } catch {
      errorMessage = error.localizedDescription
    }
  }

  func connectLiveConsole() {
    wsLoopTask?.cancel()
    wsTask?.cancel(with: .goingAway, reason: nil)
    guard !adminToken.isEmpty else { return }

    let wsBase = hubURL
      .replacingOccurrences(of: "https://", with: "wss://")
      .replacingOccurrences(of: "http://", with: "ws://")
    guard var components = URLComponents(string: "\(wsBase)/v1/console") else { return }
    components.queryItems = [URLQueryItem(name: "token", value: adminToken)]
    guard let url = components.url else { return }

    let task = URLSession.shared.webSocketTask(with: url)
    wsTask = task
    task.resume()

    wsLoopTask = Task { [weak self] in
      while !Task.isCancelled {
        do {
          let message = try await task.receive()
          guard let self else { break }
          if case .string(let text) = message {
            self.handleConsoleEvent(text)
          }
        } catch {
          break
        }
      }
    }
  }

  private func handleConsoleEvent(_ rawText: String) {
    guard let data = rawText.data(using: .utf8),
      let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let eventType = json["type"] as? String
    else { return }

    if eventType == "nodes.updated" || eventType == "approvals.updated"
      || eventType == "pairing.updated" || eventType == "superagent.message"
    {
      Task { await refreshStatus() }
    }
  }

  private func requestJSON<T: Decodable>(
    path: String,
    method: String,
    body: Data? = nil
  ) async throws -> T {
    let data = try await requestRaw(path: path, method: method, body: body)
    return try JSONDecoder().decode(T.self, from: data)
  }

  private func requestRaw(path: String, method: String, body: Data? = nil) async throws -> Data {
    guard let url = URL(string: "\(hubURL)\(path)") else {
      throw HubApiError.invalidURL
    }
    var req = URLRequest(url: url)
    req.httpMethod = method
    req.timeoutInterval = 25
    req.setValue("application/json", forHTTPHeaderField: "Content-Type")
    if !adminToken.isEmpty {
      req.setValue("Bearer \(adminToken)", forHTTPHeaderField: "Authorization")
    }
    req.httpBody = body

    let (data, response) = try await URLSession.shared.data(for: req)
    guard let http = response as? HTTPURLResponse else {
      throw HubApiError.serverError("Unexpected non-HTTP response.")
    }
    if http.statusCode == 401 {
      throw HubApiError.unauthorized
    }
    if !(200..<300).contains(http.statusCode) {
      let errMsg = (try? JSONDecoder().decode(HubErrorPayload.self, from: data))?.error
      throw HubApiError.serverError(errMsg ?? "HTTP \(http.statusCode)")
    }
    return data
  }
}
