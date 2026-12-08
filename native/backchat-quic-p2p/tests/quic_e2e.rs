#![forbid(unsafe_code)]

use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use backchat_quic_p2p::{
    BackchatIdentityFile, DEFAULT_ALPN, HOLE_PUNCH_MAGIC, P2pCandidate, QuicP2pConfig,
    STUN_MAGIC_COOKIE, STUN_MAGIC_COOKIE_BYTES, build_stun_binding_request,
    compute_ed25519_fingerprint, load_or_create_identity, parse_stun_binding_response, sha256_hex,
    start_quic_p2p_server,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Endpoint};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature};
use rustls::{DigitallySignedStruct, Error as RustlsError, SignatureScheme};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn unique_temp_identity_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before epoch")
        .as_nanos();
    let pid = std::process::id();
    std::env::temp_dir().join(format!("backchat-quic-p2p-{tag}-{pid}-{nanos}/backchat-identity.json"))
}

fn encode_stun_xor_mapped_response(tx_id: [u8; 12], mapped: SocketAddr) -> Vec<u8> {
    let mut attr_val = Vec::new();
    let x_port = mapped.port() ^ ((STUN_MAGIC_COOKIE >> 16) as u16);

    match mapped {
        SocketAddr::V4(v4) => {
            attr_val.push(0x00); // reserved
            attr_val.push(0x01); // IPv4 family
            attr_val.extend_from_slice(&x_port.to_be_bytes());
            let octets = v4.ip().octets();
            for i in 0..4 {
                attr_val.push(octets[i] ^ STUN_MAGIC_COOKIE_BYTES[i]);
            }
        }
        SocketAddr::V6(v6) => {
            attr_val.push(0x00); // reserved
            attr_val.push(0x02); // IPv6 family
            attr_val.extend_from_slice(&x_port.to_be_bytes());
            let mut mask = [0u8; 16];
            mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE_BYTES);
            mask[4..16].copy_from_slice(&tx_id);
            let octets = v6.ip().octets();
            for i in 0..16 {
                attr_val.push(octets[i] ^ mask[i]);
            }
        }
    }

    let mut attr = Vec::with_capacity(4 + attr_val.len());
    attr.extend_from_slice(&0x0020u16.to_be_bytes()); // XOR-MAPPED-ADDRESS
    attr.extend_from_slice(&(attr_val.len() as u16).to_be_bytes());
    attr.extend_from_slice(&attr_val);

    let mut packet = Vec::with_capacity(20 + attr.len());
    packet.extend_from_slice(&0x0101u16.to_be_bytes()); // Binding Success Response
    packet.extend_from_slice(&(attr.len() as u16).to_be_bytes());
    packet.extend_from_slice(&STUN_MAGIC_COOKIE_BYTES);
    packet.extend_from_slice(&tx_id);
    packet.extend_from_slice(&attr);
    packet
}

fn encode_stun_mapped_address_response(tx_id: [u8; 12], mapped: SocketAddr) -> Vec<u8> {
    let mut attr_val = Vec::new();
    match mapped {
        SocketAddr::V4(v4) => {
            attr_val.push(0x00);
            attr_val.push(0x01);
            attr_val.extend_from_slice(&v4.port().to_be_bytes());
            attr_val.extend_from_slice(&v4.ip().octets());
        }
        SocketAddr::V6(v6) => {
            attr_val.push(0x00);
            attr_val.push(0x02);
            attr_val.extend_from_slice(&v6.port().to_be_bytes());
            attr_val.extend_from_slice(&v6.ip().octets());
        }
    }

    let mut attr = Vec::with_capacity(4 + attr_val.len());
    attr.extend_from_slice(&0x0001u16.to_be_bytes()); // MAPPED-ADDRESS
    attr.extend_from_slice(&(attr_val.len() as u16).to_be_bytes());
    attr.extend_from_slice(&attr_val);

    let mut packet = Vec::with_capacity(20 + attr.len());
    packet.extend_from_slice(&0x0101u16.to_be_bytes());
    packet.extend_from_slice(&(attr.len() as u16).to_be_bytes());
    packet.extend_from_slice(&STUN_MAGIC_COOKIE_BYTES);
    packet.extend_from_slice(&tx_id);
    packet.extend_from_slice(&attr);
    packet
}

/// Custom TLS 1.3 certificate verifier that strictly pins the leaf certificate's SHA-256 hex digest.
#[derive(Debug)]
struct PinnedSha256CertVerifier {
    expected_sha256: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl PinnedSha256CertVerifier {
    fn new(expected_sha256: String) -> Self {
        #[allow(deprecated)]
        let provider = Arc::new(ring::default_provider());
        Self {
            expected_sha256: expected_sha256.to_ascii_lowercase(),
            provider,
        }
    }
}

impl ServerCertVerifier for PinnedSha256CertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let actual = sha256_hex(end_entity.as_ref());
        if actual == self.expected_sha256 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(RustlsError::General(format!(
                "pinned cert SHA-256 mismatch: expected {}, got {actual}",
                self.expected_sha256
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn build_pinned_quic_client(expected_sha256: &str, alpn: &str) -> ClientConfig {
    #[allow(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3 client builder")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedSha256CertVerifier::new(
            expected_sha256.to_string(),
        )))
        .with_no_client_auth();
    tls.alpn_protocols = vec![alpn.as_bytes().to_vec()];

    let quic_crypto = QuicClientConfig::try_from(tls).expect("QUIC client crypto config");
    ClientConfig::new(Arc::new(quic_crypto))
}

#[test]
fn test_stun_xor_mapped_ipv4_ipv6_and_tx_id_rejection() {
    let tx_id = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc,
    ];
    let req = build_stun_binding_request(tx_id);
    assert_eq!(req.len(), 20);
    assert_eq!(&req[0..2], &[0x00, 0x01]);
    assert_eq!(&req[2..4], &[0x00, 0x00]);
    assert_eq!(&req[4..8], &STUN_MAGIC_COOKIE_BYTES);
    assert_eq!(&req[8..20], &tx_id);

    // IPv4 XOR-MAPPED-ADDRESS round-trip
    let v4_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(198, 51, 100, 42), 54321));
    let v4_resp = encode_stun_xor_mapped_response(tx_id, v4_addr);
    assert_eq!(parse_stun_binding_response(&v4_resp, tx_id), Some(v4_addr));

    // IPv6 XOR-MAPPED-ADDRESS round-trip
    let v6_addr = SocketAddr::V6(SocketAddrV6::new(
        "2001:db8:85a3::8a2e:370:7334".parse::<Ipv6Addr>().unwrap(),
        49152,
        0,
        0,
    ));
    let v6_resp = encode_stun_xor_mapped_response(tx_id, v6_addr);
    assert_eq!(parse_stun_binding_response(&v6_resp, tx_id), Some(v6_addr));

    // Fallback MAPPED-ADDRESS (0x0001) IPv4 & IPv6
    let fallback_v4 = encode_stun_mapped_address_response(tx_id, v4_addr);
    assert_eq!(
        parse_stun_binding_response(&fallback_v4, tx_id),
        Some(v4_addr)
    );
    let fallback_v6 = encode_stun_mapped_address_response(tx_id, v6_addr);
    assert_eq!(
        parse_stun_binding_response(&fallback_v6, tx_id),
        Some(v6_addr)
    );

    // Wrong tx_id must be rejected
    let mut wrong_tx_id = tx_id;
    wrong_tx_id[11] ^= 0xff;
    assert_eq!(parse_stun_binding_response(&v4_resp, wrong_tx_id), None);
    assert_eq!(parse_stun_binding_response(&v6_resp, wrong_tx_id), None);

    // Corrupt magic cookie must be rejected
    let mut bad_cookie = v4_resp.clone();
    bad_cookie[4] ^= 0x01;
    assert_eq!(parse_stun_binding_response(&bad_cookie, tx_id), None);
}

#[test]
fn test_identity_json_roundtrip_and_deterministic_cert_pinning() {
    let identity_path = unique_temp_identity_path("identity");
    let parent_dir = identity_path.parent().unwrap().to_path_buf();

    // Create fresh identity file
    let id1 = load_or_create_identity(&identity_path).expect("create identity");
    assert!(identity_path.exists());

    // Verify exact on-disk JSON schema matches Track 1 backchat-identity.json
    let raw_json = fs::read_to_string(&identity_path).expect("read identity json");
    let parsed_json: serde_json::Value = serde_json::from_str(&raw_json).expect("valid json");
    assert_eq!(parsed_json["version"], 1);
    assert!(parsed_json["privateKeyBase64Url"].is_string());
    assert!(parsed_json["publicKeyBase64Url"].is_string());
    assert!(parsed_json["fingerprint"].is_string());
    assert!(parsed_json["createdAt"].is_string());

    let record: BackchatIdentityFile = serde_json::from_str(&raw_json).expect("deserialize record");
    let pub_bytes = URL_SAFE_NO_PAD
        .decode(&record.public_key_base64_url)
        .expect("decode pubkey");
    assert_eq!(pub_bytes.len(), 32);
    let mut pub_arr = [0u8; 32];
    pub_arr.copy_from_slice(&pub_bytes);
    assert_eq!(record.fingerprint, compute_ed25519_fingerprint(&pub_arr));

    // Reload from disk and verify exact equality
    let id2 = load_or_create_identity(&identity_path).expect("reload identity");
    assert_eq!(id1.seed(), id2.seed());
    assert_eq!(id1.public_key_bytes(), id2.public_key_bytes());
    assert_eq!(id1.public_key_base64_url(), id2.public_key_base64_url());
    assert_eq!(id1.fingerprint(), id2.fingerprint());
    assert_eq!(id1.created_at(), id2.created_at());

    // Deterministic X.509 self-signed cert and SHA-256 pinning
    let cert1 = id1.generate_self_signed_cert().expect("cert1");
    let cert2 = id2.generate_self_signed_cert().expect("cert2");
    assert_eq!(cert1.cert_sha256.len(), 64);
    assert_eq!(cert1.cert_sha256, cert2.cert_sha256);
    assert_eq!(cert1.cert_der.as_ref(), cert2.cert_der.as_ref());
    assert_eq!(cert1.cert_sha256, sha256_hex(cert1.cert_der.as_ref()));

    let _ = fs::remove_dir_all(parent_dir);
}

#[tokio::test]
async fn test_loopback_quic_p2p_e2e_proxy_and_cert_pinning() {
    // 1. Start a local TCP HTTP/echo server on 127.0.0.1:0.
    let tcp_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local TCP server");
    let tcp_port = tcp_listener.local_addr().unwrap().port();

    let tcp_server_task = tokio::spawn(async move {
        while let Ok((mut socket, _peer)) = tcp_listener.accept().await {
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    match socket.read(&mut buf).await {
                        Ok(0) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                        Err(_) => return,
                    }
                }
                let req_str = String::from_utf8_lossy(&req);
                let first_line = req_str.lines().next().unwrap_or("");
                let body = format!("ECHO:{first_line}");
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });

    // 2. Start QUIC P2P server pointing at the local TCP server.
    let identity_path = unique_temp_identity_path("e2e");
    let parent_dir = identity_path.parent().unwrap().to_path_buf();

    let mut config = QuicP2pConfig::new(tcp_port, identity_path);
    config.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    config.stun_host = None;

    let server = start_quic_p2p_server(config)
        .await
        .expect("start QUIC P2P server");
    let server_addr = server.local_addr();
    let pinned_sha256 = server.cert_sha256().to_string();

    // 3. Connect real Quinn QUIC client with matching SHA-256 certificate pin.
    let mut client_endpoint =
        Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0))).expect("create client endpoint");
    client_endpoint.set_default_client_config(build_pinned_quic_client(&pinned_sha256, DEFAULT_ALPN));

    let connection = client_endpoint
        .connect(server_addr, "backchat.p2p.local")
        .expect("initiate QUIC connect")
        .await
        .expect("QUIC handshake with valid pinned SHA-256 must succeed");

    // 4. Open 2 concurrent bidirectional streams and verify exact proxied HTTP responses.
    let stream_a = tokio::spawn({
        let conn = connection.clone();
        async move {
            let (mut send, mut recv) = conn.open_bi().await.expect("open bi stream A");
            send.write_all(b"GET /stream-alpha HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .expect("write stream A");
            send.finish().expect("finish stream A");
            let resp = recv.read_to_end(64 * 1024).await.expect("read stream A");
            String::from_utf8(resp).expect("utf8 stream A")
        }
    });

    let stream_b = tokio::spawn({
        let conn = connection.clone();
        async move {
            let (mut send, mut recv) = conn.open_bi().await.expect("open bi stream B");
            send.write_all(b"GET /stream-beta HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .expect("write stream B");
            send.finish().expect("finish stream B");
            let resp = recv.read_to_end(64 * 1024).await.expect("read stream B");
            String::from_utf8(resp).expect("utf8 stream B")
        }
    });

    let (resp_a, resp_b) = tokio::join!(stream_a, stream_b);
    let resp_a = resp_a.expect("join stream A");
    let resp_b = resp_b.expect("join stream B");
    assert!(
        resp_a.ends_with("ECHO:GET /stream-alpha HTTP/1.1"),
        "unexpected stream A response: {resp_a}"
    );
    assert!(
        resp_b.ends_with("ECHO:GET /stream-beta HTTP/1.1"),
        "unexpected stream B response: {resp_b}"
    );

    // 5. Verify a client with the WRONG pinned SHA-256 fails TLS handshake.
    let wrong_sha256 = "0".repeat(64);
    assert_ne!(wrong_sha256, pinned_sha256);

    let mut bad_client_endpoint =
        Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0))).expect("create bad client endpoint");
    bad_client_endpoint
        .set_default_client_config(build_pinned_quic_client(&wrong_sha256, DEFAULT_ALPN));

    let bad_connect = bad_client_endpoint
        .connect(server_addr, "backchat.p2p.local")
        .expect("initiate bad QUIC connect")
        .await;
    assert!(
        bad_connect.is_err(),
        "QUIC client with wrong pinned SHA-256 must fail TLS handshake"
    );

    connection.close(0u32.into(), b"done");
    client_endpoint.wait_idle().await;
    bad_client_endpoint.wait_idle().await;
    server.shutdown().await;
    tcp_server_task.abort();
    let _ = fs::remove_dir_all(parent_dir);
}

#[tokio::test]
async fn test_hole_punch_and_live_stun_refresh_on_bound_socket() {
    // Local mock STUN server returning an XOR-MAPPED-ADDRESS pointing to 203.0.113.77:<caller_port>.
    let mock_stun = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind mock STUN");
    let mock_stun_addr = mock_stun.local_addr().unwrap();

    let stun_task = tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok((len, peer)) = mock_stun.recv_from(&mut buf).await {
            if len >= 20 && buf[0..2] == [0x00, 0x01] && buf[4..8] == STUN_MAGIC_COOKIE_BYTES {
                let mut tx_id = [0u8; 12];
                tx_id.copy_from_slice(&buf[8..20]);
                let reflexive = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 77)), peer.port());
                let resp = encode_stun_xor_mapped_response(tx_id, reflexive);
                let _ = mock_stun.send_to(&resp, peer).await;
            }
        }
    });

    // Local UDP peer socket to observe incoming BCP2 hole-punch packets.
    let peer_udp = UdpSocket::bind("127.0.0.1:0").expect("bind peer UDP");
    peer_udp
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set read timeout");
    let peer_addr = peer_udp.local_addr().unwrap();

    let identity_path = unique_temp_identity_path("punch-stun");
    let parent_dir = identity_path.parent().unwrap().to_path_buf();

    let mut config = QuicP2pConfig::new(1, identity_path);
    config.bind_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    config.stun_host = Some(mock_stun_addr.to_string());
    config.stun_timeout = Duration::from_secs(1);

    let server = start_quic_p2p_server(config)
        .await
        .expect("start server with mock STUN");
    let bound_addr = server.local_addr();

    // Verify initial STUN srflx candidate was discovered with matching bound UDP port.
    let initial = server.candidates();
    assert!(
        initial.iter().any(|c| c.kind == "srflx"
            && c.ip == "203.0.113.77"
            && c.port == bound_addr.port()),
        "expected srflx candidate in {initial:?}"
    );

    // Fire UDP hole-punch packets and verify 3 "BCP2" packets arrive from the exact QUIC port.
    let punch_target = P2pCandidate {
        kind: "lan".to_string(),
        ip: peer_addr.ip().to_string(),
        port: peer_addr.port(),
        priority: 120,
    };
    let sent = server.punch(&[punch_target]).await;
    assert_eq!(sent, 3);

    let mut recv_buf = [0u8; 64];
    for _ in 0..3 {
        let (len, from) = peer_udp
            .recv_from(&mut recv_buf)
            .expect("receive hole-punch packet");
        assert_eq!(&recv_buf[..len], &HOLE_PUNCH_MAGIC);
        assert_eq!(from, bound_addr);
    }

    // Verify live STUN refresh works while QUIC endpoint is actively running.
    let refreshed = server.refresh_candidates().await;
    assert!(
        refreshed.iter().any(|c| c.kind == "srflx"
            && c.ip == "203.0.113.77"
            && c.port == bound_addr.port()),
        "expected refreshed srflx candidate in {refreshed:?}"
    );

    server.shutdown().await;
    stun_task.abort();
    let _ = fs::remove_dir_all(parent_dir);
}

#[test]
fn test_cli_daemon_json_protocol_ready_punch_refresh_shutdown() {
    use std::io::{BufRead, BufReader, Write as _};
    use std::process::{Command, Stdio};

    let peer_udp = UdpSocket::bind("127.0.0.1:0").expect("bind peer UDP");
    peer_udp
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set peer timeout");
    let peer_addr = peer_udp.local_addr().unwrap();

    let identity_path = unique_temp_identity_path("cli");
    let parent_dir = identity_path.parent().unwrap().to_path_buf();

    let mut child = Command::new(env!("CARGO_BIN_EXE_backchat-quic-p2p"))
        .args([
            "--local-port",
            "3773",
            "--identity-file",
            identity_path.to_str().unwrap(),
            "--no-stun",
            "--alpn",
            "backchat-p2p/1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn backchat-quic-p2p binary");

    let mut stdin = child.stdin.take().expect("child stdin");
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);

    // 1. Read "ready" JSON line immediately on startup.
    let mut ready_line = String::new();
    reader.read_line(&mut ready_line).expect("read ready line");
    let ready: serde_json::Value = serde_json::from_str(&ready_line).expect("parse ready json");
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["alpn"], "backchat-p2p/1");
    assert_eq!(ready["certSha256"].as_str().unwrap().len(), 64);
    assert!(ready["identityPub"].is_string());
    assert!(ready["e2eeFingerprint"].is_string());
    assert!(ready["localPort"].as_u64().unwrap() > 0);
    assert!(ready["candidates"].is_array());

    // 2. Send "punch" command and verify "punched" response + real BCP2 packets received.
    let punch_cmd = serde_json::json!({
        "type": "punch",
        "sessionId": "sess-42",
        "candidates": [{
            "kind": "lan",
            "ip": peer_addr.ip().to_string(),
            "port": peer_addr.port(),
            "priority": 120
        }]
    });
    writeln!(stdin, "{punch_cmd}").expect("write punch");
    stdin.flush().expect("flush punch");

    let mut punched_line = String::new();
    reader
        .read_line(&mut punched_line)
        .expect("read punched line");
    let punched: serde_json::Value =
        serde_json::from_str(&punched_line).expect("parse punched json");
    assert_eq!(punched["type"], "punched");
    assert_eq!(punched["sessionId"], "sess-42");
    assert_eq!(punched["sent"], 3);

    let mut buf = [0u8; 32];
    for _ in 0..3 {
        let (len, from) = peer_udp.recv_from(&mut buf).expect("recv BCP2 from CLI");
        assert_eq!(&buf[..len], &HOLE_PUNCH_MAGIC);
        assert_eq!(u64::from(from.port()), ready["localPort"].as_u64().unwrap());
    }

    // 3. Send "refresh" command and verify updated candidates event.
    writeln!(stdin, "{{\"type\":\"refresh\"}}").expect("write refresh");
    stdin.flush().expect("flush refresh");

    let mut refreshed_line = String::new();
    reader
        .read_line(&mut refreshed_line)
        .expect("read refresh line");
    let refreshed: serde_json::Value =
        serde_json::from_str(&refreshed_line).expect("parse refresh json");
    assert_eq!(refreshed["type"], "candidates");
    assert!(refreshed["candidates"].is_array());

    // 4. Send "shutdown" command and verify clean exit code 0.
    writeln!(stdin, "{{\"type\":\"shutdown\"}}").expect("write shutdown");
    stdin.flush().expect("flush shutdown");
    drop(stdin);

    let status = child.wait().expect("wait child");
    assert!(status.success(), "expected clean exit, got {status:?}");

    let _ = fs::remove_dir_all(parent_dir);
}
