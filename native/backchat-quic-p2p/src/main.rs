#![forbid(unsafe_code)]

use std::env;
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use backchat_quic_p2p::{
    DEFAULT_ALPN, DEFAULT_STUN_HOST, P2pCandidate, QuicP2pConfig, start_quic_p2p_server,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Debug)]
struct CliArgs {
    local_port: u16,
    identity_file: PathBuf,
    bind_addr: SocketAddr,
    stun_host: Option<String>,
    alpn: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum StdinCommand {
    Punch {
        #[serde(default, rename = "sessionId")]
        session_id: String,
        #[serde(default)]
        candidates: Vec<P2pCandidate>,
    },
    Refresh,
    Shutdown,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum StdoutEvent<'a> {
    #[serde(rename_all = "camelCase")]
    Ready {
        identity_pub: &'a str,
        e2ee_fingerprint: &'a str,
        cert_sha256: &'a str,
        alpn: &'a str,
        local_port: u16,
        candidates: Vec<P2pCandidate>,
    },
    #[serde(rename_all = "camelCase")]
    Punched { session_id: &'a str, sent: usize },
    #[serde(rename_all = "camelCase")]
    Candidates { candidates: Vec<P2pCandidate> },
    #[serde(rename_all = "camelCase")]
    Error { message: String },
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = env::args().skip(1);
    let mut local_port: Option<u16> = None;
    let mut identity_file = PathBuf::from("backchat-identity.json");
    let mut bind_addr = SocketAddr::from(([0, 0, 0, 0], 0));
    let mut stun_host = DEFAULT_STUN_HOST.to_string();
    let mut no_stun = false;
    let mut alpn = DEFAULT_ALPN.to_string();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--local-port" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--local-port requires a port value".to_string())?;
                let port: u16 = raw
                    .parse()
                    .map_err(|_| format!("invalid --local-port value: {raw}"))?;
                if port == 0 {
                    return Err("--local-port must be > 0".to_string());
                }
                local_port = Some(port);
            }
            "--identity-file" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--identity-file requires a path".to_string())?;
                identity_file = PathBuf::from(raw);
            }
            "--stun-host" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--stun-host requires a host:port value".to_string())?;
                stun_host = raw;
            }
            "--no-stun" => {
                no_stun = true;
            }
            "--alpn" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--alpn requires a protocol string".to_string())?;
                if raw.is_empty() {
                    return Err("--alpn must not be empty".to_string());
                }
                alpn = raw;
            }
            "--bind" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--bind requires an ip:port value".to_string())?;
                bind_addr = raw
                    .parse()
                    .map_err(|_| format!("invalid --bind socket address: {raw}"))?;
            }
            "--help" | "-h" => {
                return Err(usage_text().to_string());
            }
            unknown => {
                return Err(format!("unknown argument: {unknown}\n\n{}", usage_text()));
            }
        }
    }

    let local_port = local_port.ok_or_else(|| {
        format!(
            "missing required argument --local-port <port>\n\n{}",
            usage_text()
        )
    })?;

    Ok(CliArgs {
        local_port,
        identity_file,
        bind_addr,
        stun_host: if no_stun { None } else { Some(stun_host) },
        alpn,
    })
}

fn usage_text() -> &'static str {
    "Usage: backchat-quic-p2p --local-port <port> [--identity-file <path>] [--stun-host <host:port>] [--no-stun] [--alpn <alpn>] [--bind <ip:port>]"
}

fn emit_json_line(event: &StdoutEvent<'_>) -> io::Result<()> {
    let line = serde_json::to_string(event)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(line.as_bytes())?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match parse_args() {
        Ok(cli) => cli,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };

    let mut config = QuicP2pConfig::new(cli.local_port, cli.identity_file);
    config.bind_addr = cli.bind_addr;
    config.stun_host = cli.stun_host;
    config.alpn = cli.alpn;

    let handle = match start_quic_p2p_server(config).await {
        Ok(handle) => handle,
        Err(err) => {
            let _ = emit_json_line(&StdoutEvent::Error {
                message: err.to_string(),
            });
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = emit_json_line(&StdoutEvent::Ready {
        identity_pub: handle.identity_pub(),
        e2ee_fingerprint: handle.e2ee_fingerprint(),
        cert_sha256: handle.cert_sha256(),
        alpn: handle.alpn(),
        local_port: handle.local_addr().port(),
        candidates: handle.candidates(),
    }) {
        eprintln!("failed to write ready event: {err}");
        handle.shutdown().await;
        return ExitCode::FAILURE;
    }

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<StdinCommand>(trimmed) {
                    Ok(StdinCommand::Punch {
                        session_id,
                        candidates,
                    }) => {
                        let sent = handle.punch(&candidates).await;
                        if emit_json_line(&StdoutEvent::Punched {
                            session_id: &session_id,
                            sent,
                        })
                        .is_err()
                        {
                            break;
                        }
                    }
                    Ok(StdinCommand::Refresh) => {
                        let candidates = handle.refresh_candidates().await;
                        if emit_json_line(&StdoutEvent::Candidates { candidates }).is_err() {
                            break;
                        }
                    }
                    Ok(StdinCommand::Shutdown) => {
                        break;
                    }
                    Err(err) => {
                        let _ = emit_json_line(&StdoutEvent::Error {
                            message: format!("invalid stdin command: {err}"),
                        });
                    }
                }
            }
            Ok(None) => {
                // EOF on stdin -> clean shutdown.
                break;
            }
            Err(err) => {
                let _ = emit_json_line(&StdoutEvent::Error {
                    message: format!("stdin read error: {err}"),
                });
                break;
            }
        }
    }

    handle.shutdown().await;
    ExitCode::SUCCESS
}
