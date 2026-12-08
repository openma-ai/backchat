#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt::{self, Debug, Display};
use std::fs;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::SigningKey;
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, IdleTimeout, ServerConfig, TransportConfig, UdpPoller, VarInt};
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ED25519, SanType, SerialNumber};
use rustls::crypto::ring;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpStream, lookup_host};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

/// Default QUIC ALPN protocol identifier for Backchat P2P connections.
pub const DEFAULT_ALPN: &str = "backchat-p2p/1";

/// Default STUN server used for server-reflexive NAT address discovery.
pub const DEFAULT_STUN_HOST: &str = "stun.cloudflare.com:3478";

/// 4-byte UDP hole-punch magic payload (`"BCP2"`).
pub const HOLE_PUNCH_MAGIC: [u8; 4] = [0x42, 0x43, 0x50, 0x32];

/// RFC 5389 STUN magic cookie (`0x2112A442`).
pub const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
pub const STUN_MAGIC_COOKIE_BYTES: [u8; 4] = STUN_MAGIC_COOKIE.to_be_bytes();

const STUN_BINDING_REQUEST: u16 = 0x0001;
const STUN_BINDING_SUCCESS_RESPONSE: u16 = 0x0101;
const STUN_ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const STUN_ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// RFC 8410 Ed25519 PKCS#8 v1 DER prefix (16 bytes) preceding the raw 32-byte seed.
const ED25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06,
    0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

const IDENTITY_VERSION: u32 = 1;
const HOLE_PUNCH_ROUNDS: usize = 3;
const HOLE_PUNCH_INTERVAL: Duration = Duration::from_millis(50);

/// Error type for Backchat QUIC P2P operations.
#[derive(Debug)]
pub enum P2pError {
    Io(io::Error),
    Json(serde_json::Error),
    InvalidIdentity(String),
    Crypto(String),
    Quic(String),
    Random(String),
}

impl Display for P2pError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Json(err) => write!(f, "JSON error: {err}"),
            Self::InvalidIdentity(msg) => write!(f, "invalid identity: {msg}"),
            Self::Crypto(msg) => write!(f, "crypto error: {msg}"),
            Self::Quic(msg) => write!(f, "QUIC error: {msg}"),
            Self::Random(msg) => write!(f, "RNG error: {msg}"),
        }
    }
}

impl std::error::Error for P2pError {}

impl From<io::Error> for P2pError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for P2pError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// On-disk JSON format for `backchat-identity.json` (shared across Tracks 1-3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackchatIdentityFile {
    pub version: u32,
    pub private_key_base64_url: String,
    pub public_key_base64_url: String,
    pub fingerprint: String,
    pub created_at: String,
}

/// In-memory Ed25519 identity derived from `backchat-identity.json`.
#[derive(Clone)]
pub struct BackchatIdentity {
    seed: [u8; 32],
    public_key: [u8; 32],
    public_key_base64_url: String,
    fingerprint: String,
    created_at: String,
}

impl Debug for BackchatIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackchatIdentity")
            .field("public_key_base64_url", &self.public_key_base64_url)
            .field("fingerprint", &self.fingerprint)
            .field("created_at", &self.created_at)
            .finish()
    }
}

/// Deterministically generated self-signed X.509 certificate and SHA-256 pin.
pub struct GeneratedCertificate {
    pub cert_der: CertificateDer<'static>,
    pub pkcs8_der: PrivatePkcs8KeyDer<'static>,
    pub cert_sha256: String,
}

impl BackchatIdentity {
    /// Constructs a `BackchatIdentity` from a 32-byte Ed25519 seed.
    pub fn from_seed(seed: [u8; 32], created_at: String) -> Self {
        let signing_key = SigningKey::from_bytes(&seed);
        let public_key = signing_key.verifying_key().to_bytes();
        let public_key_base64_url = URL_SAFE_NO_PAD.encode(public_key);
        let fingerprint = compute_ed25519_fingerprint(&public_key);
        Self {
            seed,
            public_key,
            public_key_base64_url,
            fingerprint,
            created_at,
        }
    }

    /// Generates a fresh random Ed25519 identity using OS CSPRNG.
    pub fn generate() -> Result<Self, P2pError> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|err| P2pError::Random(err.to_string()))?;
        Ok(Self::from_seed(seed, format_utc_now_rfc3339()))
    }

    pub fn seed(&self) -> &[u8; 32] {
        &self.seed
    }

    pub fn public_key_bytes(&self) -> &[u8; 32] {
        &self.public_key
    }

    pub fn public_key_base64_url(&self) -> &str {
        &self.public_key_base64_url
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn created_at(&self) -> &str {
        &self.created_at
    }

    pub fn to_file_record(&self) -> BackchatIdentityFile {
        BackchatIdentityFile {
            version: IDENTITY_VERSION,
            private_key_base64_url: URL_SAFE_NO_PAD.encode(self.seed),
            public_key_base64_url: self.public_key_base64_url.clone(),
            fingerprint: self.fingerprint.clone(),
            created_at: self.created_at.clone(),
        }
    }

    /// Builds RFC 8410 Ed25519 PKCS#8 v1 DER bytes (16-byte prefix + 32-byte seed).
    pub fn pkcs8_der(&self) -> Vec<u8> {
        let mut der = Vec::with_capacity(48);
        der.extend_from_slice(&ED25519_PKCS8_PREFIX);
        der.extend_from_slice(&self.seed);
        der
    }

    /// Generates a deterministic self-signed X.509 certificate signed by this Ed25519 key
    /// and computes its lowercase hex SHA-256 digest (`cert_sha256`) for TLS 1.3 pinning.
    pub fn generate_self_signed_cert(&self) -> Result<GeneratedCertificate, P2pError> {
        let pkcs8_bytes = self.pkcs8_der();
        let pkcs8_der = PrivatePkcs8KeyDer::from(pkcs8_bytes);
        let private_key_der = PrivateKeyDer::Pkcs8(pkcs8_der.clone_key());
        let key_pair = KeyPair::from_der_and_sign_algo(&private_key_der, &PKCS_ED25519)
            .map_err(|err| P2pError::Crypto(format!("failed to load Ed25519 PKCS#8 key: {err}")))?;

        let mut params = CertificateParams::new(Vec::<String>::new())
            .map_err(|err| P2pError::Crypto(format!("failed to create certificate params: {err}")))?;

        // Fixed validity window + deterministic serial number ensure deterministic DER & SHA-256 pin
        // across restarts for the same Ed25519 identity.
        params.not_before = rcgen::date_time_ymd(2025, 1, 1);
        params.not_after = rcgen::date_time_ymd(2035, 1, 1);

        let mut serial_hasher = Sha256::new();
        serial_hasher.update(b"backchat-quic-p2p-cert-serial-v1:");
        serial_hasher.update(self.public_key);
        let serial_digest = serial_hasher.finalize();
        let mut serial_bytes = [0u8; 16];
        serial_bytes.copy_from_slice(&serial_digest[..16]);
        // Keep positive non-zero ASN.1 INTEGER (clear MSB, set bit 0 of first byte).
        serial_bytes[0] = (serial_bytes[0] & 0x7f) | 0x01;
        params.serial_number = Some(SerialNumber::from_slice(&serial_bytes));

        let mut dn = DistinguishedName::new();
        let cn_suffix: String = self.fingerprint.chars().take(16).collect();
        dn.push(DnType::CommonName, format!("backchat-{cn_suffix}"));
        params.distinguished_name = dn;

        let dns_p2p = "backchat.p2p.local"
            .try_into()
            .map_err(|err| P2pError::Crypto(format!("invalid DNS SAN: {err}")))?;
        let dns_localhost = "localhost"
            .try_into()
            .map_err(|err| P2pError::Crypto(format!("invalid localhost SAN: {err}")))?;
        params.subject_alt_names = vec![
            SanType::DnsName(dns_p2p),
            SanType::DnsName(dns_localhost),
            SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        ];

        let cert = params
            .self_signed(&key_pair)
            .map_err(|err| P2pError::Crypto(format!("failed to self-sign certificate: {err}")))?;
        let cert_der = cert.der().clone();
        let cert_sha256 = sha256_hex(cert_der.as_ref());

        Ok(GeneratedCertificate {
            cert_der,
            pkcs8_der,
            cert_sha256,
        })
    }
}

/// Computes unpadded `base64url(sha256(public_key_32))`.
pub fn compute_ed25519_fingerprint(public_key: &[u8; 32]) -> String {
    let digest = Sha256::digest(public_key);
    URL_SAFE_NO_PAD.encode(digest)
}

/// Computes lowercase hex SHA-256 digest of arbitrary bytes (64 hex chars).
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Loads `backchat-identity.json` if present, or creates and persists a new identity file.
pub fn load_or_create_identity(path: &Path) -> Result<BackchatIdentity, P2pError> {
    if path.exists() {
        let raw = fs::read_to_string(path)?;
        let record: BackchatIdentityFile = serde_json::from_str(&raw)?;
        if record.version != IDENTITY_VERSION {
            return Err(P2pError::InvalidIdentity(format!(
                "unsupported identity version: {}",
                record.version
            )));
        }

        let seed_bytes = decode_base64url(&record.private_key_base64_url)?;
        if seed_bytes.len() != 32 {
            return Err(P2pError::InvalidIdentity(format!(
                "expected 32-byte Ed25519 private key seed, got {} bytes",
                seed_bytes.len()
            )));
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&seed_bytes);

        let identity = BackchatIdentity::from_seed(seed, record.created_at);
        if identity.public_key_base64_url != record.public_key_base64_url.trim_end_matches('=') {
            return Err(P2pError::InvalidIdentity(
                "publicKeyBase64Url does not match derived Ed25519 public key".to_string(),
            ));
        }
        if identity.fingerprint != record.fingerprint.trim_end_matches('=') {
            return Err(P2pError::InvalidIdentity(
                "fingerprint does not match sha256(publicKey)".to_string(),
            ));
        }
        return Ok(identity);
    }

    let identity = BackchatIdentity::generate()?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&identity.to_file_record())?;
    write_private_file(path, json.as_bytes())?;
    Ok(identity)
}

fn decode_base64url(input: &str) -> Result<Vec<u8>, P2pError> {
    let trimmed = input.trim().trim_end_matches('=');
    URL_SAFE_NO_PAD
        .decode(trimmed)
        .map_err(|err| P2pError::InvalidIdentity(format!("invalid base64url encoding: {err}")))
}

fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, contents)
    }
}

/// Formats current UTC time as ISO-8601 / RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`) without external crates.
fn format_utc_now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

// ---------------------------------------------------------------------------
// RFC 5389 STUN Client (pure Rust, zero external STUN dependencies)
// ---------------------------------------------------------------------------

/// Builds a 20-byte RFC 5389 STUN Binding Request packet with magic cookie `0x2112A442`.
pub fn build_stun_binding_request(tx_id: [u8; 12]) -> [u8; 20] {
    let mut packet = [0u8; 20];
    packet[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    // Message length = 0 (no attributes).
    packet[2..4].copy_from_slice(&0u16.to_be_bytes());
    packet[4..8].copy_from_slice(&STUN_MAGIC_COOKIE_BYTES);
    packet[8..20].copy_from_slice(&tx_id);
    packet
}

/// Parses an RFC 5389 STUN Binding Success Response, validating magic cookie and transaction ID.
///
/// Prefers `XOR-MAPPED-ADDRESS (0x0020)` (IPv4 & IPv6) and falls back to `MAPPED-ADDRESS (0x0001)`.
pub fn parse_stun_binding_response(packet: &[u8], expected_tx_id: [u8; 12]) -> Option<SocketAddr> {
    if packet.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([packet[0], packet[1]]);
    if msg_type != STUN_BINDING_SUCCESS_RESPONSE {
        return None;
    }
    let msg_len = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    if !msg_len.is_multiple_of(4) || 20 + msg_len > packet.len() {
        return None;
    }
    if packet[4..8] != STUN_MAGIC_COOKIE_BYTES {
        return None;
    }
    if packet[8..20] != expected_tx_id {
        return None;
    }

    let attrs = &packet[20..20 + msg_len];
    let mut offset = 0usize;
    let mut fallback_mapped: Option<SocketAddr> = None;

    while offset + 4 <= attrs.len() {
        let attr_type = u16::from_be_bytes([attrs[offset], attrs[offset + 1]]);
        let attr_len = u16::from_be_bytes([attrs[offset + 2], attrs[offset + 3]]) as usize;
        let value_start = offset + 4;
        let value_end = value_start.checked_add(attr_len)?;
        if value_end > attrs.len() {
            return None;
        }
        let value = &attrs[value_start..value_end];

        match attr_type {
            STUN_ATTR_XOR_MAPPED_ADDRESS => {
                if let Some(addr) = parse_xor_mapped_address(value, expected_tx_id) {
                    return Some(addr);
                }
            }
            STUN_ATTR_MAPPED_ADDRESS if fallback_mapped.is_none() => {
                fallback_mapped = parse_mapped_address(value);
            }
            _ => {}
        }

        let padded_len = (attr_len + 3) & !3;
        offset = value_start.checked_add(padded_len)?;
    }

    fallback_mapped
}

fn parse_xor_mapped_address(value: &[u8], tx_id: [u8; 12]) -> Option<SocketAddr> {
    if value.len() < 4 {
        return None;
    }
    let family = value[1];
    let x_port = u16::from_be_bytes([value[2], value[3]]);
    let port = x_port ^ ((STUN_MAGIC_COOKIE >> 16) as u16);

    match family {
        0x01 => {
            if value.len() < 8 {
                return None;
            }
            let ip = [
                value[4] ^ STUN_MAGIC_COOKIE_BYTES[0],
                value[5] ^ STUN_MAGIC_COOKIE_BYTES[1],
                value[6] ^ STUN_MAGIC_COOKIE_BYTES[2],
                value[7] ^ STUN_MAGIC_COOKIE_BYTES[3],
            ];
            Some(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), port)))
        }
        0x02 => {
            if value.len() < 20 {
                return None;
            }
            let mut mask = [0u8; 16];
            mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE_BYTES);
            mask[4..16].copy_from_slice(&tx_id);
            let mut ip = [0u8; 16];
            for i in 0..16 {
                ip[i] = value[4 + i] ^ mask[i];
            }
            Some(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::from(ip),
                port,
                0,
                0,
            )))
        }
        _ => None,
    }
}

fn parse_mapped_address(value: &[u8]) -> Option<SocketAddr> {
    if value.len() < 4 {
        return None;
    }
    let family = value[1];
    let port = u16::from_be_bytes([value[2], value[3]]);
    match family {
        0x01 => {
            if value.len() < 8 {
                return None;
            }
            let ip = Ipv4Addr::new(value[4], value[5], value[6], value[7]);
            Some(SocketAddr::V4(SocketAddrV4::new(ip, port)))
        }
        0x02 => {
            if value.len() < 20 {
                return None;
            }
            let mut ip = [0u8; 16];
            ip.copy_from_slice(&value[4..20]);
            Some(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::from(ip),
                port,
                0,
                0,
            )))
        }
        _ => None,
    }
}

/// Probes a STUN server from the exact UDP socket bound for QUIC so the discovered
/// NAT reflexive port matches the QUIC endpoint.
pub fn discover_stun_addr(
    socket: &UdpSocket,
    stun_addr: SocketAddr,
    timeout: Duration,
) -> Option<SocketAddr> {
    let mut tx_id = [0u8; 12];
    getrandom::fill(&mut tx_id).ok()?;
    let request = build_stun_binding_request(tx_id);

    let prev_timeout = socket.read_timeout().ok().flatten();
    let deadline = Instant::now() + timeout;
    let retransmit_interval = Duration::from_millis(400);

    let mut last_send = Instant::now() - retransmit_interval;
    let mut buf = [0u8; 1500];
    let mut result = None;

    while Instant::now() < deadline {
        let now = Instant::now();
        if now.duration_since(last_send) >= retransmit_interval {
            if socket.send_to(&request, stun_addr).is_err() {
                break;
            }
            last_send = now;
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let step_timeout = remaining.min(retransmit_interval);
        let _ = socket.set_read_timeout(Some(step_timeout));

        match socket.recv_from(&mut buf) {
            Ok((len, _peer)) => {
                if let Some(mapped) = parse_stun_binding_response(&buf[..len], tx_id) {
                    result = Some(mapped);
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }
    }

    let _ = socket.set_read_timeout(prev_timeout);
    result
}

// ---------------------------------------------------------------------------
// Local LAN / IPv6 & Server-Reflexive Candidate Discovery
// ---------------------------------------------------------------------------

/// A P2P connectivity candidate advertised to peers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pCandidate {
    pub kind: String,
    pub ip: String,
    pub port: u16,
    pub priority: u32,
}

/// Discovers local non-loopback IPv4 (`"lan"`) and non-link-local IPv6 (`"ipv6"`)
/// interface addresses paired with `bound_port`, sorted by descending priority.
pub fn discover_local_candidates(bound_port: u16) -> Vec<P2pCandidate> {
    let mut candidates = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            let ip = iface.ip();
            if let Some((kind, priority)) = classify_local_ip(ip) {
                candidates.push(P2pCandidate {
                    kind: kind.to_string(),
                    ip: ip.to_string(),
                    port: bound_port,
                    priority,
                });
            }
        }
    }
    dedup_and_sort_candidates(candidates)
}

/// Combines local interface candidates with an optional STUN server-reflexive candidate,
/// deduplicating by `(ip, port)` and sorting deterministically by descending priority.
pub fn build_candidates(bound_port: u16, srflx: Option<SocketAddr>) -> Vec<P2pCandidate> {
    let mut candidates = discover_local_candidates(bound_port);
    if let Some(mapped) = srflx {
        candidates.push(P2pCandidate {
            kind: "srflx".to_string(),
            ip: mapped.ip().to_string(),
            port: mapped.port(),
            priority: 80,
        });
    }
    dedup_and_sort_candidates(candidates)
}

fn classify_local_ip(ip: IpAddr) -> Option<(&'static str, u32)> {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() || v4.is_unspecified() || v4.is_link_local() || v4.is_multicast() {
                return None;
            }
            let priority = if v4.is_private() { 120 } else { 110 };
            Some(("lan", priority))
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_ipv6_link_local(v6)
            {
                return None;
            }
            let priority = if is_ipv6_unique_local(v6) { 95 } else { 100 };
            Some(("ipv6", priority))
        }
    }
}

fn is_ipv6_link_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

fn is_ipv6_unique_local(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

fn dedup_and_sort_candidates(candidates: Vec<P2pCandidate>) -> Vec<P2pCandidate> {
    let mut by_addr: HashMap<(String, u16), P2pCandidate> = HashMap::new();
    for candidate in candidates {
        let key = (candidate.ip.clone(), candidate.port);
        match by_addr.get(&key) {
            Some(existing) if existing.priority >= candidate.priority => {}
            _ => {
                by_addr.insert(key, candidate);
            }
        }
    }
    let mut out: Vec<P2pCandidate> = by_addr.into_values().collect();
    out.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.ip.cmp(&b.ip))
            .then_with(|| a.port.cmp(&b.port))
    });
    out
}

// ---------------------------------------------------------------------------
// Live STUN-intercepting AsyncUdpSocket wrapper for Quinn
// ---------------------------------------------------------------------------

struct PendingStunProbe {
    tx_id: [u8; 12],
    responder: oneshot::Sender<SocketAddr>,
}

struct StunAwareUdpSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    pending_probe: Arc<Mutex<Option<PendingStunProbe>>>,
}

impl Debug for StunAwareUdpSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StunAwareUdpSocket")
            .field("local_addr", &self.inner.local_addr())
            .finish()
    }
}

impl AsyncUdpSocket for StunAwareUdpSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            match self.inner.poll_recv(cx, bufs, meta) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                Poll::Ready(Ok(count)) => {
                    // Fast path: if no STUN refresh probe is active, forward straight to Quinn.
                    let has_probe = self
                        .pending_probe
                        .lock()
                        .map(|guard| guard.is_some())
                        .unwrap_or(false);
                    if !has_probe {
                        return Poll::Ready(Ok(count));
                    }

                    let mut intercepted_any = false;
                    for i in 0..count {
                        let pkt_len = meta[i].len.min(bufs[i].len());
                        let packet = &bufs[i][..pkt_len];
                        if packet.len() >= 20
                            && packet[0..2] == STUN_BINDING_SUCCESS_RESPONSE.to_be_bytes()
                            && packet[4..8] == STUN_MAGIC_COOKIE_BYTES
                        {
                            let mut guard = match self.pending_probe.lock() {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            if let Some(ref probe) = *guard
                                && let Some(mapped) =
                                    parse_stun_binding_response(packet, probe.tx_id)
                            {
                                if let Some(taken) = guard.take() {
                                    let _ = taken.responder.send(mapped);
                                }
                                meta[i].len = 0;
                                intercepted_any = true;
                            }
                        }
                    }

                    if !intercepted_any {
                        return Poll::Ready(Ok(count));
                    }

                    // Compact out zeroed STUN datagrams if any non-STUN packets were in the same batch.
                    let mut kept = 0usize;
                    for i in 0..count {
                        if meta[i].len > 0 {
                            if kept != i {
                                let len = meta[i].len;
                                let copy_buf = bufs[i][..len].to_vec();
                                bufs[kept][..len].copy_from_slice(&copy_buf);
                                meta[kept] = meta[i];
                            }
                            kept += 1;
                        }
                    }
                    if kept > 0 {
                        return Poll::Ready(Ok(kept));
                    }
                    // All packets in this batch were intercepted STUN responses; poll again to register waker.
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

// ---------------------------------------------------------------------------
// QUIC P2P Server & Bidirectional Stream <-> TCP Loopback Reverse Proxy
// ---------------------------------------------------------------------------

/// Configuration for [`start_quic_p2p_server`].
#[derive(Debug, Clone)]
pub struct QuicP2pConfig {
    /// Local TCP port on `127.0.0.1` that QUIC bidirectional streams proxy to (strict loopback).
    pub local_port: u16,
    /// Path to `backchat-identity.json` (loaded if present, created if absent).
    pub identity_file: PathBuf,
    /// Local UDP bind address for the QUIC endpoint (default `0.0.0.0:0`).
    pub bind_addr: SocketAddr,
    /// Optional STUN server `host:port` (e.g. `stun.cloudflare.com:3478`). `None` disables STUN.
    pub stun_host: Option<String>,
    /// Timeout for STUN discovery probes.
    pub stun_timeout: Duration,
    /// QUIC ALPN protocol identifier (default `backchat-p2p/1`).
    pub alpn: String,
}

impl QuicP2pConfig {
    pub fn new(local_port: u16, identity_file: PathBuf) -> Self {
        Self {
            local_port,
            identity_file,
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
            stun_host: Some(DEFAULT_STUN_HOST.to_string()),
            stun_timeout: Duration::from_secs(2),
            alpn: DEFAULT_ALPN.to_string(),
        }
    }
}

/// Handle to a running Backchat QUIC P2P reverse-proxy server.
pub struct QuicP2pHandle {
    endpoint: Endpoint,
    local_addr: SocketAddr,
    punch_socket: Arc<UdpSocket>,
    pending_stun_probe: Arc<Mutex<Option<PendingStunProbe>>>,
    stun_host: Option<String>,
    stun_timeout: Duration,
    identity_pub: String,
    e2ee_fingerprint: String,
    cert_sha256: String,
    alpn: String,
    candidates: Arc<RwLock<Vec<P2pCandidate>>>,
    shutdown_notify: Arc<Notify>,
    accept_task: Mutex<Option<JoinHandle<()>>>,
}

impl QuicP2pHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn cert_sha256(&self) -> &str {
        &self.cert_sha256
    }

    pub fn identity_pub(&self) -> &str {
        &self.identity_pub
    }

    pub fn e2ee_fingerprint(&self) -> &str {
        &self.e2ee_fingerprint
    }

    pub fn alpn(&self) -> &str {
        &self.alpn
    }

    pub fn candidates(&self) -> Vec<P2pCandidate> {
        self.candidates
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Fires 3 spaced UDP hole-punch packets (`"BCP2"`) per candidate directly from the
    /// bound QUIC UDP socket so NAT pinholes match the QUIC endpoint port.
    ///
    /// Returns the total number of UDP packets successfully sent.
    pub async fn punch(&self, candidates: &[P2pCandidate]) -> usize {
        let targets: Vec<SocketAddr> = candidates
            .iter()
            .filter_map(|c| c.ip.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, c.port)))
            .collect();

        if targets.is_empty() {
            return 0;
        }

        let mut sent = 0usize;
        for round in 0..HOLE_PUNCH_ROUNDS {
            for target in &targets {
                if self.punch_socket.send_to(&HOLE_PUNCH_MAGIC, target).is_ok() {
                    sent += 1;
                }
            }
            if round + 1 < HOLE_PUNCH_ROUNDS {
                tokio::time::sleep(HOLE_PUNCH_INTERVAL).await;
            }
        }
        sent
    }

    /// Re-probes STUN (if configured) on the bound QUIC UDP socket and refreshes the
    /// local + server-reflexive candidate list.
    pub async fn refresh_candidates(&self) -> Vec<P2pCandidate> {
        let srflx = if let Some(ref host) = self.stun_host {
            self.probe_stun_live(host, self.stun_timeout).await
        } else {
            None
        };
        let updated = build_candidates(self.local_addr.port(), srflx);
        if let Ok(mut guard) = self.candidates.write() {
            *guard = updated.clone();
        }
        updated
    }

    async fn probe_stun_live(&self, stun_host: &str, timeout: Duration) -> Option<SocketAddr> {
        let stun_addr = resolve_stun_addr(stun_host, self.local_addr.is_ipv4()).await?;
        let mut tx_id = [0u8; 12];
        getrandom::fill(&mut tx_id).ok()?;
        let request = build_stun_binding_request(tx_id);

        let (tx, mut rx) = oneshot::channel();
        {
            let mut guard = self.pending_stun_probe.lock().ok()?;
            *guard = Some(PendingStunProbe {
                tx_id,
                responder: tx,
            });
        }

        let deadline = tokio::time::Instant::now() + timeout;
        let retransmit = Duration::from_millis(400);
        let mut result = None;

        while tokio::time::Instant::now() < deadline {
            if self.punch_socket.send_to(&request, stun_addr).is_err() {
                break;
            }
            let wait = deadline
                .saturating_duration_since(tokio::time::Instant::now())
                .min(retransmit);
            match tokio::time::timeout(wait, &mut rx).await {
                Ok(Ok(mapped)) => {
                    result = Some(mapped);
                    break;
                }
                Ok(Err(_)) => break,
                Err(_) => continue,
            }
        }

        if let Ok(mut guard) = self.pending_stun_probe.lock()
            && guard.as_ref().is_some_and(|p| p.tx_id == tx_id)
        {
            guard.take();
        }

        result
    }

    /// Gracefully shuts down the QUIC endpoint and stops accepting new connections.
    pub async fn shutdown(&self) {
        self.shutdown_notify.notify_waiters();
        self.endpoint.close(VarInt::from_u32(0), b"shutdown");
        let task = self
            .accept_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(handle) = task {
            let _ = handle.await;
        }
        let _ = tokio::time::timeout(Duration::from_millis(250), self.endpoint.wait_idle()).await;
    }
}

/// Starts the Backchat QUIC P2P server and loopback TCP reverse proxy.
pub async fn start_quic_p2p_server(config: QuicP2pConfig) -> Result<QuicP2pHandle, P2pError> {
    let identity = load_or_create_identity(&config.identity_file)?;
    let generated_cert = identity.generate_self_signed_cert()?;

    let udp_socket = UdpSocket::bind(config.bind_addr)?;
    let local_addr = udp_socket.local_addr()?;

    // Run optional STUN probe on the EXACT bound UDP socket before handing it to Quinn
    // so the NAT port mapping matches the QUIC endpoint.
    let srflx = if let Some(ref host) = config.stun_host {
        if let Some(stun_addr) = resolve_stun_addr(host, local_addr.is_ipv4()).await {
            let probe_socket = udp_socket.try_clone()?;
            let timeout = config.stun_timeout;
            tokio::task::spawn_blocking(move || discover_stun_addr(&probe_socket, stun_addr, timeout))
                .await
                .ok()
                .flatten()
        } else {
            None
        }
    } else {
        None
    };

    let candidates = build_candidates(local_addr.port(), srflx);
    let punch_socket = Arc::new(udp_socket.try_clone()?);

    let server_config = build_quinn_server_config(&generated_cert, config.alpn.as_bytes())?;

    let runtime = quinn::default_runtime()
        .ok_or_else(|| P2pError::Quic("no async runtime available for Quinn".to_string()))?;
    let wrapped_udp = runtime.wrap_udp_socket(udp_socket)?;
    let pending_stun_probe: Arc<Mutex<Option<PendingStunProbe>>> = Arc::new(Mutex::new(None));
    let stun_aware_socket = Arc::new(StunAwareUdpSocket {
        inner: wrapped_udp,
        pending_probe: pending_stun_probe.clone(),
    });

    let endpoint = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        Some(server_config),
        stun_aware_socket,
        runtime,
    )?;

    let shutdown_notify = Arc::new(Notify::new());
    let accept_endpoint = endpoint.clone();
    let accept_shutdown = shutdown_notify.clone();
    let target_local_port = config.local_port;

    let accept_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = accept_shutdown.notified() => break,
                incoming = accept_endpoint.accept() => {
                    let Some(incoming) = incoming else {
                        break;
                    };
                    tokio::spawn(handle_incoming_connection(incoming, target_local_port));
                }
            }
        }
    });

    Ok(QuicP2pHandle {
        endpoint,
        local_addr,
        punch_socket,
        pending_stun_probe,
        stun_host: config.stun_host,
        stun_timeout: config.stun_timeout,
        identity_pub: identity.public_key_base64_url().to_string(),
        e2ee_fingerprint: identity.fingerprint().to_string(),
        cert_sha256: generated_cert.cert_sha256,
        alpn: config.alpn,
        candidates: Arc::new(RwLock::new(candidates)),
        shutdown_notify,
        accept_task: Mutex::new(Some(accept_task)),
    })
}

fn build_quinn_server_config(
    cert: &GeneratedCertificate,
    alpn: &[u8],
) -> Result<ServerConfig, P2pError> {
    #[allow(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let mut tls_config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| P2pError::Crypto(format!("TLS 1.3 config error: {err}")))?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert_der.clone()],
            PrivateKeyDer::Pkcs8(cert.pkcs8_der.clone_key()),
        )
        .map_err(|err| P2pError::Crypto(format!("TLS cert error: {err}")))?;

    tls_config.alpn_protocols = vec![alpn.to_vec()];

    let quic_crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls_config)
        .map_err(|err| P2pError::Quic(format!("QUIC TLS config error: {err}")))?;

    let mut transport = TransportConfig::default();
    transport.keep_alive_interval(Some(Duration::from_secs(15)));
    let idle = IdleTimeout::try_from(Duration::from_secs(60))
        .map_err(|err| P2pError::Quic(format!("invalid idle timeout: {err}")))?;
    transport.max_idle_timeout(Some(idle));
    transport.max_concurrent_bidi_streams(VarInt::from_u32(256));

    let mut server_config = ServerConfig::with_crypto(Arc::new(quic_crypto));
    server_config.transport_config(Arc::new(transport));
    Ok(server_config)
}

async fn resolve_stun_addr(stun_host: &str, prefer_ipv4: bool) -> Option<SocketAddr> {
    if let Ok(addr) = stun_host.parse::<SocketAddr>() {
        return Some(addr);
    }
    let addrs: Vec<SocketAddr> = lookup_host(stun_host).await.ok()?.collect();
    addrs
        .iter()
        .copied()
        .find(|addr| addr.is_ipv4() == prefer_ipv4)
        .or_else(|| addrs.first().copied())
}

async fn handle_incoming_connection(incoming: quinn::Incoming, local_port: u16) {
    let Ok(connection) = incoming.await else {
        return;
    };

    while let Ok((send_stream, recv_stream)) = connection.accept_bi().await {
        tokio::spawn(proxy_quic_stream_to_loopback(
            send_stream,
            recv_stream,
            local_port,
        ));
    }
}

async fn proxy_quic_stream_to_loopback(
    mut quic_send: quinn::SendStream,
    mut quic_recv: quinn::RecvStream,
    local_port: u16,
) {
    // Strict anti-SSRF invariant: only ever connect to 127.0.0.1:<local_port>.
    let loopback = SocketAddr::from(([127, 0, 0, 1], local_port));
    let Ok(mut tcp) = TcpStream::connect(loopback).await else {
        let _ = quic_send.reset(VarInt::from_u32(1));
        let _ = quic_recv.stop(VarInt::from_u32(1));
        return;
    };
    let _ = tcp.set_nodelay(true);

    let (mut tcp_read, mut tcp_write) = tcp.split();

    let client_to_local = async {
        let _ = tokio::io::copy(&mut quic_recv, &mut tcp_write).await;
        let _ = tcp_write.shutdown().await;
    };

    let local_to_client = async {
        let _ = tokio::io::copy(&mut tcp_read, &mut quic_send).await;
        let _ = quic_send.finish();
    };

    tokio::join!(client_to_local, local_to_client);
}
