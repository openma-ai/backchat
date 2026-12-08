import CryptoKit
import Darwin
import ExpoModulesCore
import Foundation
import Network
import Security

private let defaultBackchatP2pAlpn = "backchat-p2p/1"
private let defaultConnectTimeoutMs = 400
private let defaultStunTimeoutMs = 400
private let holePunchMagic: [UInt8] = [0x42, 0x43, 0x50, 0x32] // "BCP2"
private let stunMagicCookie: UInt32 = 0x2112_A442
private let stunMagicCookieBytes: [UInt8] = [0x21, 0x12, 0xA4, 0x42]
private let stunBindingRequestType: UInt16 = 0x0001
private let stunBindingSuccessResponseType: UInt16 = 0x0101
private let stunAttrMappedAddress: UInt16 = 0x0001
private let stunAttrXorMappedAddress: UInt16 = 0x0020

/// Native iOS Expo Module providing zero-dependency STUN candidate discovery, UDP hole punching,
/// certificate-pinned `NWProtocolQUIC` P2P connection racing, and a loopback TCP-to-QUIC stream
/// bridge built exclusively on Apple system frameworks (`Network`, `CryptoKit`, `Security`, `Darwin`).
public final class BackchatQuicP2pModule: Module {
  private let discoveryQueue = DispatchQueue(
    label: "com.t3tools.backchat-quic-p2p.discovery",
    qos: .userInitiated,
    attributes: .concurrent
  )
  private let lock = NSLock()
  private var sessions: [String: QuicTunnelSession] = [:]

  public func definition() -> ModuleDefinition {
    Name("BackchatQuicP2p")

    AsyncFunction("isAvailable") { () -> Bool in
      if #available(iOS 15.0, *) {
        return true
      }
      return false
    }

    AsyncFunction("discoverCandidates") { (stunHost: String, stunPort: Int, timeoutMs: Int) async -> [[String: Any]] in
      let clampedTimeoutMs = min(max(timeoutMs > 0 ? timeoutMs : defaultStunTimeoutMs, 100), 10_000)
      return await withCheckedContinuation { continuation in
        self.discoveryQueue.async {
          let candidates = CandidateDiscovery.discover(
            stunHost: stunHost,
            stunPort: stunPort,
            timeoutMs: clampedTimeoutMs
          )
          continuation.resume(returning: candidates.map { $0.toDictionary() })
        }
      }
    }

    AsyncFunction("connectP2p") { (options: [String: Any]) async -> [String: Any] in
      guard #available(iOS 15.0, *) else {
        return ["connected": false, "reason": "failed"]
      }

      guard let rawFingerprint = options["expectedCertSha256"] as? String,
            let expectedDigest = parseSha256Hex(rawFingerprint) else {
        // Fail closed whenever the pinned certificate fingerprint is absent or malformed.
        return ["connected": false, "reason": "failed"]
      }

      let rawAlpn = (options["alpn"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
      let alpn = rawAlpn.isEmpty ? defaultBackchatP2pAlpn : rawAlpn

      let rawTimeoutMs = (options["timeoutMs"] as? NSNumber)?.intValue ?? defaultConnectTimeoutMs
      let timeoutMs = min(max(rawTimeoutMs, 50), 15_000)

      let rawCandidates = options["candidates"] as? [[String: Any]] ?? []
      let candidates = rawCandidates
        .compactMap(P2pCandidate.fromDictionary)
        .sorted { $0.priority > $1.priority }

      guard !candidates.isEmpty else {
        return ["connected": false, "reason": "failed"]
      }

      let outcome = await QuicP2pConnector.connect(
        candidates: candidates,
        expectedDigest: expectedDigest,
        alpn: alpn,
        timeoutMs: timeoutMs
      )

      switch outcome {
      case .connected(let session, let winner, let boundPort):
        let sessionId = session.id
        self.storeSession(session)
        session.onTerminated = { [weak module = self] terminatedId in
          module?.removeSession(id: terminatedId)
        }
        return [
          "connected": true,
          "sessionId": sessionId,
          "localProxyUrl": "http://127.0.0.1:\(boundPort)",
          "remoteIp": winner.ip,
          "remotePort": Int(winner.port),
          "kind": winner.kind,
        ]
      case .failed(let reason):
        return [
          "connected": false,
          "reason": reason,
        ]
      }
    }

    AsyncFunction("disconnectP2p") { (sessionId: String) async in
      let trimmed = sessionId.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmed.isEmpty else { return }
      let session = self.removeSession(id: trimmed)
      session?.close()
    }

    OnDestroy {
      let activeSessions = self.removeAllSessions()
      for session in activeSessions {
        session.close()
      }
    }
  }

  private func storeSession(_ session: QuicTunnelSession) {
    lock.lock()
    sessions[session.id] = session
    lock.unlock()
  }

  @discardableResult
  private func removeSession(id: String) -> QuicTunnelSession? {
    lock.lock()
    let session = sessions.removeValue(forKey: id)
    lock.unlock()
    return session
  }

  private func removeAllSessions() -> [QuicTunnelSession] {
    lock.lock()
    let all = Array(sessions.values)
    sessions.removeAll()
    lock.unlock()
    return all
  }
}

// MARK: - Models & Cryptographic Helpers

private struct P2pCandidate: Hashable, Sendable {
  let kind: String
  let ip: String
  let port: UInt16
  let priority: Int

  func toDictionary() -> [String: Any] {
    [
      "kind": kind,
      "ip": ip,
      "port": Int(port),
      "priority": priority,
    ]
  }

  static func fromDictionary(_ dict: [String: Any]) -> P2pCandidate? {
    guard let rawIp = dict["ip"] as? String else { return nil }
    let ip = rawIp.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !ip.isEmpty else { return nil }
    guard let rawPort = (dict["port"] as? NSNumber)?.intValue,
          rawPort >= 1, rawPort <= 65_535 else {
      return nil
    }
    let kind = ((dict["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
      .flatMap { $0.isEmpty ? nil : $0 } ?? "unknown"
    let priority = (dict["priority"] as? NSNumber)?.intValue ?? 0
    return P2pCandidate(kind: kind, ip: ip, port: UInt16(rawPort), priority: priority)
  }
}

/// Parses a 64-character lowercase/uppercase hex SHA-256 digest into 32 raw bytes.
/// Returns nil for any empty, short, long, or non-hex input (fail-closed).
private func parseSha256Hex(_ hex: String) -> [UInt8]? {
  let normalized = hex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
  let scalars = Array(normalized.utf8)
  guard scalars.count == 64 else { return nil }

  var bytes = [UInt8]()
  bytes.reserveCapacity(32)

  var idx = 0
  while idx < 64 {
    guard let high = hexNibble(scalars[idx]),
          let low = hexNibble(scalars[idx + 1]) else {
      return nil
    }
    bytes.append((high << 4) | low)
    idx += 2
  }
  return bytes
}

private func hexNibble(_ ascii: UInt8) -> UInt8? {
  switch ascii {
  case 48...57: return ascii - 48       // '0'...'9'
  case 97...102: return ascii - 87      // 'a'...'f'
  default: return nil
  }
}

/// Constant-time comparison of two equal-length byte buffers to avoid timing side channels.
private func constantTimeEqual(_ lhs: [UInt8], _ rhs: [UInt8]) -> Bool {
  guard lhs.count == rhs.count, !lhs.isEmpty else { return false }
  var diff: UInt8 = 0
  for i in 0..<lhs.count {
    diff |= lhs[i] ^ rhs[i]
  }
  return diff == 0
}

// MARK: - Local Interface & RFC 5389 STUN Candidate Discovery

private enum CandidateDiscovery {
  static func discover(stunHost: String, stunPort: Int, timeoutMs: Int) -> [P2pCandidate] {
    var discovered: [P2pCandidate] = []
    var localUdpPort: UInt16 = 0

    let trimmedHost = stunHost.trimmingCharacters(in: .whitespacesAndNewlines)
    if !trimmedHost.isEmpty, stunPort >= 1, stunPort <= 65_535 {
      let stunResult = queryStunServer(
        host: trimmedHost,
        port: UInt16(stunPort),
        timeoutMs: timeoutMs
      )
      localUdpPort = stunResult.localPort
      if let srflx = stunResult.candidate {
        discovered.append(srflx)
      }
    }

    discovered.append(contentsOf: collectLocalInterfaceCandidates(localPort: localUdpPort))

    // Deduplicate while keeping the highest-priority entry per (kind, ip, port).
    var seen = Set<String>()
    var unique: [P2pCandidate] = []
    for candidate in discovered.sorted(by: { $0.priority > $1.priority }) {
      let key = "\(candidate.kind)|\(candidate.ip)|\(candidate.port)"
      if seen.insert(key).inserted {
        unique.append(candidate)
      }
    }
    return unique
  }

  private static func collectLocalInterfaceCandidates(localPort: UInt16) -> [P2pCandidate] {
    var ifaddrPointer: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&ifaddrPointer) == 0, let firstAddr = ifaddrPointer else {
      return []
    }
    defer { freeifaddrs(ifaddrPointer) }

    var results: [P2pCandidate] = []
    var current: UnsafeMutablePointer<ifaddrs>? = firstAddr

    while let cursor = current {
      defer { current = cursor.pointee.ifa_next }

      let flags = Int32(cursor.pointee.ifa_flags)
      let isUp = (flags & IFF_UP) != 0
      let isLoopback = (flags & IFF_LOOPBACK) != 0
      guard isUp, !isLoopback, let addrPtr = cursor.pointee.ifa_addr else {
        continue
      }

      let family = Int32(addrPtr.pointee.sa_family)
      if family == AF_INET {
        let sin = addrPtr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
        let ipHostOrder = UInt32(bigEndian: sin.sin_addr.s_addr)
        let firstOctet = (ipHostOrder >> 24) & 0xFF
        let secondOctet = (ipHostOrder >> 16) & 0xFF
        // Skip loopback (127.0.0.0/8), unspecified (0.0.0.0/8), and link-local APIPA (169.254.0.0/16).
        if firstOctet == 0 || firstOctet == 127 || (firstOctet == 169 && secondOctet == 254) {
          continue
        }
        if let ip = formatIPv4(sin.sin_addr) {
          results.append(P2pCandidate(kind: "lan", ip: ip, port: localPort, priority: 90))
        }
      } else if family == AF_INET6 {
        let sin6 = addrPtr.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { $0.pointee }
        let bytes = withUnsafeBytes(of: sin6.sin6_addr) { Array($0) }
        guard bytes.count == 16 else { continue }
        // Skip unspecified (::), loopback (::1), link-local (fe80::/10), and multicast (ff00::/8).
        let isUnspecified = bytes.allSatisfy { $0 == 0 }
        let isLoopback6 = bytes.dropLast().allSatisfy { $0 == 0 } && bytes[15] == 1
        let isLinkLocal = bytes[0] == 0xFE && (bytes[1] & 0xC0) == 0x80
        let isMulticast = bytes[0] == 0xFF
        if isUnspecified || isLoopback6 || isLinkLocal || isMulticast {
          continue
        }
        if let ip = formatIPv6(sin6.sin6_addr) {
          results.append(P2pCandidate(kind: "ipv6", ip: ip, port: localPort, priority: 85))
        }
      }
    }

    return results
  }

  private static func queryStunServer(
    host: String,
    port: UInt16,
    timeoutMs: Int
  ) -> (candidate: P2pCandidate?, localPort: UInt16) {
    var hints = addrinfo()
    hints.ai_family = AF_UNSPEC
    hints.ai_socktype = SOCK_DGRAM
    hints.ai_protocol = IPPROTO_UDP

    var res: UnsafeMutablePointer<addrinfo>?
    let portString = String(port)
    guard getaddrinfo(host, portString, &hints, &res) == 0, let addrList = res else {
      return (nil, 0)
    }
    defer { freeaddrinfo(addrList) }

    // Prefer IPv4 addrinfo first for consistent NAT reflexive discovery, falling back to first entry.
    var selected: UnsafeMutablePointer<addrinfo>? = nil
    var cursor: UnsafeMutablePointer<addrinfo>? = addrList
    while let entry = cursor {
      if entry.pointee.ai_family == AF_INET {
        selected = entry
        break
      }
      if selected == nil {
        selected = entry
      }
      cursor = entry.pointee.ai_next
    }
    guard let target = selected, let targetAddr = target.pointee.ai_addr else {
      return (nil, 0)
    }

    let fd = socket(target.pointee.ai_family, SOCK_DGRAM, IPPROTO_UDP)
    guard fd >= 0 else { return (nil, 0) }
    defer { Darwin.close(fd) }

    // Bind explicitly to an ephemeral local port so getsockname returns the bound port.
    if target.pointee.ai_family == AF_INET {
      var localAddr = sockaddr_in()
      localAddr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
      localAddr.sin_family = sa_family_t(AF_INET)
      localAddr.sin_port = 0
      localAddr.sin_addr = in_addr(s_addr: INADDR_ANY.bigEndian)
      _ = withUnsafePointer(to: &localAddr) { ptr in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
        }
      }
    } else if target.pointee.ai_family == AF_INET6 {
      var localAddr6 = sockaddr_in6()
      localAddr6.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
      localAddr6.sin6_family = sa_family_t(AF_INET6)
      localAddr6.sin6_port = 0
      localAddr6.sin6_addr = in6addr_any
      _ = withUnsafePointer(to: &localAddr6) { ptr in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in6>.size))
        }
      }
    }

    let localPort = readLocalSocketPort(fd: fd, family: target.pointee.ai_family)

    let transactionId = randomBytes(count: 12)
    let request = buildStunBindingRequest(transactionId: transactionId)

    let sent = request.withUnsafeBytes { rawBuf -> ssize_t in
      guard let base = rawBuf.baseAddress else { return -1 }
      return sendto(fd, base, request.count, 0, targetAddr, target.pointee.ai_addrlen)
    }
    guard sent == request.count else {
      return (nil, localPort)
    }

    let deadlineNs = DispatchTime.now().uptimeNanoseconds + UInt64(timeoutMs) * 1_000_000
    var recvBuf = [UInt8](repeating: 0, count: 1024)

    while true {
      let nowNs = DispatchTime.now().uptimeNanoseconds
      if nowNs >= deadlineNs {
        return (nil, localPort)
      }
      let remainingMs = Int32(min((deadlineNs - nowNs) / 1_000_000, UInt64(Int32.max)))
      if remainingMs <= 0 {
        return (nil, localPort)
      }

      var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
      let ready = poll(&pfd, 1, remainingMs)
      if ready < 0 {
        if errno == EINTR { continue }
        return (nil, localPort)
      }
      if ready == 0 {
        return (nil, localPort)
      }
      guard (pfd.revents & Int16(POLLIN)) != 0 else {
        return (nil, localPort)
      }

      let bytesRead = recvBuf.withUnsafeMutableBytes { rawBuf -> ssize_t in
        guard let base = rawBuf.baseAddress else { return -1 }
        return recvfrom(fd, base, rawBuf.count, 0, nil, nil)
      }
      guard bytesRead >= 20 else { continue }

      if let mapped = parseStunBindingResponse(
        bytes: Array(recvBuf.prefix(bytesRead)),
        expectedTransactionId: transactionId
      ) {
        return (
          P2pCandidate(kind: "srflx", ip: mapped.ip, port: mapped.port, priority: 100),
          localPort
        )
      }
    }
  }

  private static func buildStunBindingRequest(transactionId: [UInt8]) -> [UInt8] {
    var packet = [UInt8]()
    packet.reserveCapacity(20)
    // Message Type: Binding Request (0x0001)
    packet.append(UInt8((stunBindingRequestType >> 8) & 0xFF))
    packet.append(UInt8(stunBindingRequestType & 0xFF))
    // Message Length: 0
    packet.append(0x00)
    packet.append(0x00)
    // RFC 5389 Magic Cookie: 0x2112A442
    packet.append(contentsOf: stunMagicCookieBytes)
    // 96-bit Transaction ID
    packet.append(contentsOf: transactionId.prefix(12))
    return packet
  }

  private static func parseStunBindingResponse(
    bytes: [UInt8],
    expectedTransactionId: [UInt8]
  ) -> (ip: String, port: UInt16)? {
    guard bytes.count >= 20, expectedTransactionId.count == 12 else { return nil }

    let messageType = (UInt16(bytes[0]) << 8) | UInt16(bytes[1])
    guard messageType == stunBindingSuccessResponseType else { return nil }

    let messageLength = Int((UInt16(bytes[2]) << 8) | UInt16(bytes[3]))
    let endOffset = min(20 + messageLength, bytes.count)

    let magic = (UInt32(bytes[4]) << 24)
      | (UInt32(bytes[5]) << 16)
      | (UInt32(bytes[6]) << 8)
      | UInt32(bytes[7])
    guard magic == stunMagicCookie else { return nil }

    guard Array(bytes[8..<20]) == expectedTransactionId else { return nil }

    var fallbackMapped: (ip: String, port: UInt16)?
    var offset = 20

    while offset + 4 <= endOffset {
      let attrType = (UInt16(bytes[offset]) << 8) | UInt16(bytes[offset + 1])
      let attrLen = Int((UInt16(bytes[offset + 2]) << 8) | UInt16(bytes[offset + 3]))
      let valueStart = offset + 4
      let valueEnd = valueStart + attrLen
      guard valueEnd <= endOffset else { break }

      let value = Array(bytes[valueStart..<valueEnd])
      if attrType == stunAttrXorMappedAddress {
        if let decoded = decodeStunAddress(
          value: value,
          xor: true,
          transactionId: expectedTransactionId
        ) {
          return decoded
        }
      } else if attrType == stunAttrMappedAddress && fallbackMapped == nil {
        fallbackMapped = decodeStunAddress(
          value: value,
          xor: false,
          transactionId: expectedTransactionId
        )
      }

      // RFC 5389 attributes are padded to 4-byte boundaries.
      let paddedLen = (attrLen + 3) & ~3
      offset = valueStart + paddedLen
    }

    return fallbackMapped
  }

  private static func decodeStunAddress(
    value: [UInt8],
    xor: Bool,
    transactionId: [UInt8]
  ) -> (ip: String, port: UInt16)? {
    guard value.count >= 8 else { return nil }
    let family = value[1]
    let rawPort = (UInt16(value[2]) << 8) | UInt16(value[3])
    let port = xor ? (rawPort ^ UInt16((stunMagicCookie >> 16) & 0xFFFF)) : rawPort
    guard port > 0 else { return nil }

    if family == 0x01 {
      var octets = Array(value[4..<8])
      if xor {
        for i in 0..<4 {
          octets[i] ^= stunMagicCookieBytes[i]
        }
      }
      var addr = in_addr()
      withUnsafeMutableBytes(of: &addr) { dst in
        dst.copyBytes(from: octets)
      }
      guard let ip = formatIPv4(addr) else { return nil }
      return (ip, port)
    } else if family == 0x02, value.count >= 20 {
      var octets = Array(value[4..<20])
      if xor {
        let xorKey = stunMagicCookieBytes + transactionId
        for i in 0..<16 {
          octets[i] ^= xorKey[i]
        }
      }
      var addr6 = in6_addr()
      withUnsafeMutableBytes(of: &addr6) { dst in
        dst.copyBytes(from: octets)
      }
      guard let ip = formatIPv6(addr6) else { return nil }
      return (ip, port)
    }

    return nil
  }

  private static func readLocalSocketPort(fd: Int32, family: Int32) -> UInt16 {
    if family == AF_INET {
      var addr = sockaddr_in()
      var len = socklen_t(MemoryLayout<sockaddr_in>.size)
      let rc = withUnsafeMutablePointer(to: &addr) { ptr in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          getsockname(fd, $0, &len)
        }
      }
      return rc == 0 ? UInt16(bigEndian: addr.sin_port) : 0
    } else if family == AF_INET6 {
      var addr6 = sockaddr_in6()
      var len = socklen_t(MemoryLayout<sockaddr_in6>.size)
      let rc = withUnsafeMutablePointer(to: &addr6) { ptr in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
          getsockname(fd, $0, &len)
        }
      }
      return rc == 0 ? UInt16(bigEndian: addr6.sin6_port) : 0
    }
    return 0
  }

  private static func randomBytes(count: Int) -> [UInt8] {
    var bytes = [UInt8](repeating: 0, count: count)
    let status = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
    if status != errSecSuccess {
      for i in 0..<count {
        bytes[i] = UInt8.random(in: 0...255)
      }
    }
    return bytes
  }
}

private func formatIPv4(_ addr: in_addr) -> String? {
  var copy = addr
  var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
  guard inet_ntop(AF_INET, &copy, &buffer, socklen_t(INET_ADDRSTRLEN)) != nil else {
    return nil
  }
  return String(cString: buffer)
}

private func formatIPv6(_ addr: in6_addr) -> String? {
  var copy = addr
  var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
  guard inet_ntop(AF_INET6, &copy, &buffer, socklen_t(INET6_ADDRSTRLEN)) != nil else {
    return nil
  }
  let formatted = String(cString: buffer)
  if let pctIndex = formatted.firstIndex(of: "%") {
    return String(formatted[..<pctIndex])
  }
  return formatted
}

// MARK: - UDP Hole Punching

private enum UdpHolePuncher {
  static func fireSimultaneousPunches(to candidates: [P2pCandidate]) {
    let ipv4Fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
    let ipv6Fd = socket(AF_INET6, SOCK_DGRAM, IPPROTO_UDP)
    defer {
      if ipv4Fd >= 0 { Darwin.close(ipv4Fd) }
      if ipv6Fd >= 0 { Darwin.close(ipv6Fd) }
    }

    for candidate in candidates {
      var addr4 = in_addr()
      if ipv4Fd >= 0, inet_pton(AF_INET, candidate.ip, &addr4) == 1 {
        var sin = sockaddr_in()
        sin.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        sin.sin_family = sa_family_t(AF_INET)
        sin.sin_port = candidate.port.bigEndian
        sin.sin_addr = addr4
        _ = withUnsafePointer(to: &sin) { sinPtr in
          sinPtr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
            holePunchMagic.withUnsafeBytes { buf in
              sendto(
                ipv4Fd,
                buf.baseAddress,
                holePunchMagic.count,
                0,
                saPtr,
                socklen_t(MemoryLayout<sockaddr_in>.size)
              )
            }
          }
        }
        continue
      }

      var addr6 = in6_addr()
      if ipv6Fd >= 0, inet_pton(AF_INET6, candidate.ip, &addr6) == 1 {
        var sin6 = sockaddr_in6()
        sin6.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
        sin6.sin6_family = sa_family_t(AF_INET6)
        sin6.sin6_port = candidate.port.bigEndian
        sin6.sin6_addr = addr6
        _ = withUnsafePointer(to: &sin6) { sin6Ptr in
          sin6Ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
            holePunchMagic.withUnsafeBytes { buf in
              sendto(
                ipv6Fd,
                buf.baseAddress,
                holePunchMagic.count,
                0,
                saPtr,
                socklen_t(MemoryLayout<sockaddr_in6>.size)
              )
            }
          }
        }
      }
    }
  }
}

// MARK: - Certificate-Pinned QUIC P2P Race & Loopback Multiplex Proxy

@available(iOS 15.0, *)
private enum QuicConnectOutcome {
  case connected(session: QuicTunnelSession, winner: P2pCandidate, boundPort: UInt16)
  case failed(reason: String)
}

@available(iOS 15.0, *)
private enum QuicP2pConnector {
  static func connect(
    candidates: [P2pCandidate],
    expectedDigest: [UInt8],
    alpn: String,
    timeoutMs: Int
  ) async -> QuicConnectOutcome {
    await withCheckedContinuation { continuation in
      let coordinator = RaceCoordinator(
        candidates: candidates,
        expectedDigest: expectedDigest,
        alpn: alpn,
        timeoutMs: timeoutMs,
        completion: { outcome in
          continuation.resume(returning: outcome)
        }
      )
      coordinator.start()
    }
  }

  static func makePinnedQuicParameters(
    alpn: String,
    expectedDigest: [UInt8],
    verifyQueue: DispatchQueue
  ) -> NWParameters {
    let quicOptions = NWProtocolQUIC.Options(alpn: [alpn])
    quicOptions.direction = .bidirectional
    quicOptions.initialMaxStreamsBidirectional = 128
    quicOptions.initialMaxStreamsUnidirectional = 16
    quicOptions.initialMaxData = 4 * 1024 * 1024
    quicOptions.initialMaxStreamDataBidirectionalLocal = 1024 * 1024
    quicOptions.initialMaxStreamDataBidirectionalRemote = 1024 * 1024
    quicOptions.idleTimeout = 30_000

    let securityOptions = quicOptions.securityProtocolOptions
    sec_protocol_options_set_min_tls_protocol_version(securityOptions, .TLSv13)
    sec_protocol_options_set_verify_block(
      securityOptions,
      { _, secTrust, verifyComplete in
        let trust = sec_trust_copy_ref(secTrust).takeRetainedValue()
        guard let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
              let leaf = chain.first else {
          verifyComplete(false)
          return
        }
        let derData = SecCertificateCopyData(leaf) as Data
        let digest = Array(SHA256.hash(data: derData))
        verifyComplete(constantTimeEqual(digest, expectedDigest))
      },
      verifyQueue
    )

    return NWParameters(quic: quicOptions)
  }
}

@available(iOS 15.0, *)
private final class RaceCoordinator: @unchecked Sendable {
  private let queue = DispatchQueue(label: "com.t3tools.backchat-quic-p2p.race")
  private let verifyQueue = DispatchQueue(label: "com.t3tools.backchat-quic-p2p.tls-verify")
  private let candidates: [P2pCandidate]
  private let expectedDigest: [UInt8]
  private let alpn: String
  private let timeoutMs: Int
  private var completion: ((QuicConnectOutcome) -> Void)?

  private var pendingGroups: [Int: NWConnectionGroup] = [:]
  private var failedIndices = Set<Int>()
  private var winnerChosen = false
  private var finished = false
  private var pendingSession: QuicTunnelSession?
  private var timeoutWorkItem: DispatchWorkItem?

  init(
    candidates: [P2pCandidate],
    expectedDigest: [UInt8],
    alpn: String,
    timeoutMs: Int,
    completion: @escaping (QuicConnectOutcome) -> Void
  ) {
    self.candidates = candidates
    self.expectedDigest = expectedDigest
    self.alpn = alpn
    self.timeoutMs = timeoutMs
    self.completion = completion
  }

  func start() {
    queue.async { [self] in
      // Fire simultaneous UDP hole-punch packets before starting QUIC handshakes.
      UdpHolePuncher.fireSimultaneousPunches(to: candidates)

      let timeoutWork = DispatchWorkItem { [weak self] in
        self?.handleTimeout()
      }
      self.timeoutWorkItem = timeoutWork
      queue.asyncAfter(deadline: .now() + .milliseconds(timeoutMs), execute: timeoutWork)

      var startedCount = 0
      for (index, candidate) in candidates.enumerated() {
        guard let nwPort = NWEndpoint.Port(rawValue: candidate.port) else {
          failedIndices.insert(index)
          continue
        }

        let endpoint = NWEndpoint.hostPort(host: NWEndpoint.Host(candidate.ip), port: nwPort)
        let parameters = QuicP2pConnector.makePinnedQuicParameters(
          alpn: alpn,
          expectedDigest: expectedDigest,
          verifyQueue: verifyQueue
        )
        let group = NWConnectionGroup(with: NWMultiplexGroup(to: endpoint), using: parameters)
        pendingGroups[index] = group
        startedCount += 1

        group.stateUpdateHandler = { [weak self] state in
          self?.handleGroupState(index: index, candidate: candidate, group: group, state: state)
        }
        group.start(queue: queue)
      }

      if startedCount == 0 {
        finish(with: .failed(reason: "failed"))
      }
    }
  }

  private func handleGroupState(
    index: Int,
    candidate: P2pCandidate,
    group: NWConnectionGroup,
    state: NWConnectionGroup.State
  ) {
    guard !finished, !winnerChosen else { return }

    switch state {
    case .ready:
      winnerChosen = true
      pendingGroups.removeValue(forKey: index)
      // Cancel all losing attempts immediately.
      for losingGroup in pendingGroups.values {
        losingGroup.stateUpdateHandler = nil
        losingGroup.cancel()
      }
      pendingGroups.removeAll()
      group.stateUpdateHandler = nil

      let session = QuicTunnelSession(group: group, alpn: alpn)
      self.pendingSession = session
      session.startLoopbackProxy { [weak self] result in
        guard let self else {
          session.close()
          return
        }
        self.queue.async {
          guard !self.finished else {
            session.close()
            return
          }
          self.pendingSession = nil
          switch result {
          case .success(let boundPort):
            self.finish(with: .connected(session: session, winner: candidate, boundPort: boundPort))
          case .failure:
            session.close()
            self.finish(with: .failed(reason: "failed"))
          }
        }
      }

    case .failed, .cancelled:
      markCandidateFailed(index: index)

    case .waiting(let error):
      // A TLS pinning failure surfaces as a waiting/failed TLS error; reject promptly.
      if case .tls = error {
        markCandidateFailed(index: index)
      }

    default:
      break
    }
  }

  private func markCandidateFailed(index: Int) {
    guard !finished, !winnerChosen else { return }
    if let group = pendingGroups.removeValue(forKey: index) {
      group.stateUpdateHandler = nil
      group.cancel()
    }
    failedIndices.insert(index)
    if failedIndices.count >= candidates.count {
      finish(with: .failed(reason: "failed"))
    }
  }

  private func handleTimeout() {
    guard !finished else { return }
    finish(with: .failed(reason: "timeout"))
  }

  private func finish(with outcome: QuicConnectOutcome) {
    guard !finished else { return }
    finished = true
    timeoutWorkItem?.cancel()
    timeoutWorkItem = nil

    for group in pendingGroups.values {
      group.stateUpdateHandler = nil
      group.cancel()
    }
    pendingGroups.removeAll()

    if case .failed = outcome {
      pendingSession?.close()
      pendingSession = nil
    }

    let callback = completion
    completion = nil
    callback?(outcome)
  }
}

/// Owns a winning certificate-pinned QUIC `NWConnectionGroup` and a local `127.0.0.1` TCP listener.
/// Each accepted loopback TCP stream is bridged 1:1 onto a new bidirectional QUIC stream inside
/// the multiplexed `NWConnectionGroup`.
@available(iOS 15.0, *)
private final class QuicTunnelSession: @unchecked Sendable {
  let id: String = UUID().uuidString
  var onTerminated: ((String) -> Void)?

  private let queue = DispatchQueue(label: "com.t3tools.backchat-quic-p2p.session")
  private let group: NWConnectionGroup
  private let alpn: String
  private var listener: NWListener?
  private var bridges: [ObjectIdentifier: QuicStreamBridge] = [:]
  private var closed = false

  init(group: NWConnectionGroup, alpn: String) {
    self.group = group
    self.alpn = alpn
  }

  func startLoopbackProxy(completion: @escaping (Result<UInt16, Error>) -> Void) {
    queue.async { [self] in
      guard !closed else {
        completion(.failure(CocoaError(.userCancelled)))
        return
      }

      let tcpParameters = NWParameters.tcp
      tcpParameters.allowLocalEndpointReuse = true
      tcpParameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)

      let listener: NWListener
      do {
        listener = try NWListener(using: tcpParameters)
      } catch {
        completion(.failure(error))
        return
      }
      self.listener = listener

      var settled = false
      let settle: (Result<UInt16, Error>) -> Void = { result in
        guard !settled else { return }
        settled = true
        completion(result)
      }

      self.group.stateUpdateHandler = { [weak self] state in
        switch state {
        case .failed, .cancelled:
          self?.close()
        default:
          break
        }
      }

      listener.stateUpdateHandler = { [weak self, weak listener] state in
        switch state {
        case .ready:
          if let port = listener?.port?.rawValue, port > 0 {
            settle(.success(port))
          } else {
            settle(.failure(CocoaError(.fileNoSuchFile)))
            self?.close()
          }
        case .failed(let error):
          settle(.failure(error))
          self?.close()
        case .cancelled:
          settle(.failure(CocoaError(.userCancelled)))
        default:
          break
        }
      }

      listener.newConnectionHandler = { [weak self] localConnection in
        self?.acceptLocalConnection(localConnection)
      }

      listener.start(queue: queue)
    }
  }

  private func acceptLocalConnection(_ localConnection: NWConnection) {
    guard !closed else {
      localConnection.cancel()
      return
    }

    let streamOptions = NWProtocolQUIC.Options(alpn: [alpn])
    streamOptions.direction = .bidirectional
    guard let quicStream = NWConnection(from: group, using: streamOptions) else {
      localConnection.cancel()
      return
    }

    let bridge = QuicStreamBridge(
      local: localConnection,
      quic: quicStream,
      queue: queue,
      onClose: { [weak self] closedBridge in
        self?.bridges.removeValue(forKey: ObjectIdentifier(closedBridge))
      }
    )
    bridges[ObjectIdentifier(bridge)] = bridge
    bridge.start()
  }

  func close() {
    queue.async { [self] in
      guard !closed else { return }
      closed = true

      listener?.stateUpdateHandler = nil
      listener?.newConnectionHandler = nil
      listener?.cancel()
      listener = nil

      let activeBridges = Array(bridges.values)
      bridges.removeAll()
      for bridge in activeBridges {
        bridge.close()
      }

      group.stateUpdateHandler = nil
      group.cancel()

      let notify = onTerminated
      onTerminated = nil
      notify?(id)
    }
  }
}

/// Pumps bytes bidirectionally between one local loopback TCP `NWConnection` and one bidirectional
/// QUIC stream (`NWConnection`) with backpressure and graceful half-close handling.
@available(iOS 15.0, *)
private final class QuicStreamBridge: @unchecked Sendable {
  private let local: NWConnection
  private let quic: NWConnection
  private let queue: DispatchQueue
  private let onClose: (QuicStreamBridge) -> Void
  private var localReadDone = false
  private var quicReadDone = false
  private var closed = false

  init(
    local: NWConnection,
    quic: NWConnection,
    queue: DispatchQueue,
    onClose: @escaping (QuicStreamBridge) -> Void
  ) {
    self.local = local
    self.quic = quic
    self.queue = queue
    self.onClose = onClose
  }

  func start() {
    local.stateUpdateHandler = { [weak self] state in
      if case .failed = state { self?.close() }
      if case .cancelled = state { self?.close() }
    }
    quic.stateUpdateHandler = { [weak self] state in
      if case .failed = state { self?.close() }
      if case .cancelled = state { self?.close() }
    }

    local.start(queue: queue)
    quic.start(queue: queue)

    pumpLocalToQuic()
    pumpQuicToLocal()
  }

  func close() {
    guard !closed else { return }
    closed = true
    local.stateUpdateHandler = nil
    quic.stateUpdateHandler = nil
    local.cancel()
    quic.cancel()
    onClose(self)
  }

  private func maybeCloseAfterHalfClose() {
    if localReadDone && quicReadDone {
      close()
    }
  }

  private func pumpLocalToQuic() {
    local.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) {
      [weak self] data, _, isComplete, error in
      guard let self, !self.closed else { return }

      if let data, !data.isEmpty {
        let context: NWConnection.ContentContext = isComplete ? .finalMessage : .defaultMessage
        self.quic.send(
          content: data,
          contentContext: context,
          isComplete: isComplete,
          completion: .contentProcessed { [weak self] sendError in
            guard let self, !self.closed else { return }
            if sendError != nil {
              self.close()
            } else if isComplete {
              self.localReadDone = true
              self.maybeCloseAfterHalfClose()
            } else {
              self.pumpLocalToQuic()
            }
          }
        )
      } else if isComplete {
        self.quic.send(
          content: nil,
          contentContext: .finalMessage,
          isComplete: true,
          completion: .contentProcessed { [weak self] sendError in
            guard let self, !self.closed else { return }
            if sendError != nil {
              self.close()
            } else {
              self.localReadDone = true
              self.maybeCloseAfterHalfClose()
            }
          }
        )
      } else if error != nil {
        self.close()
      } else {
        self.pumpLocalToQuic()
      }
    }
  }

  private func pumpQuicToLocal() {
    quic.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) {
      [weak self] data, _, isComplete, error in
      guard let self, !self.closed else { return }

      if let data, !data.isEmpty {
        let context: NWConnection.ContentContext = isComplete ? .finalMessage : .defaultMessage
        self.local.send(
          content: data,
          contentContext: context,
          isComplete: isComplete,
          completion: .contentProcessed { [weak self] sendError in
            guard let self, !self.closed else { return }
            if sendError != nil {
              self.close()
            } else if isComplete {
              self.quicReadDone = true
              self.maybeCloseAfterHalfClose()
            } else {
              self.pumpQuicToLocal()
            }
          }
        )
      } else if isComplete {
        self.local.send(
          content: nil,
          contentContext: .finalMessage,
          isComplete: true,
          completion: .contentProcessed { [weak self] sendError in
            guard let self, !self.closed else { return }
            if sendError != nil {
              self.close()
            } else {
              self.quicReadDone = true
              self.maybeCloseAfterHalfClose()
            }
          }
        )
      } else if error != nil {
        self.close()
      } else {
        self.pumpQuicToLocal()
      }
    }
  }
}
