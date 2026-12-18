use atlas_scanner::paths::{
    ensure_writable_data_dir, is_portable_mode, resolve_data_dir_path, set_portable_mode,
};
use atlas_scanner::platform::desktop::validate_loopback_url;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

/// CLI configuration parsed when launching `atlas-desktop`.
#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub data_dir: PathBuf,
    pub server_url: Option<String>,
    pub focus_path: Option<String>,
}

impl LaunchConfig {
    pub fn from_args(args: &[String]) -> Self {
        let portable = args.iter().any(|a| a == "--portable") || is_portable_mode();
        if portable {
            set_portable_mode(true);
        }

        let explicit_dir = args
            .windows(2)
            .find(|w| w[0] == "--data-dir")
            .map(|w| PathBuf::from(&w[1]));

        let data_dir = explicit_dir.unwrap_or_else(|| resolve_data_dir_path(portable));
        let _ = ensure_writable_data_dir(&data_dir);

        let server_url = args
            .windows(2)
            .find(|w| w[0] == "--url")
            .map(|w| w[1].clone())
            .filter(|u| validate_loopback_url(u).is_ok() || parse_loopback_target(u).is_some());

        let focus_path = args
            .windows(2)
            .find(|w| w[0] == "--focus-path")
            .map(|w| w[1].clone());

        Self {
            data_dir,
            server_url,
            focus_path,
        }
    }
}

/// Parses a validated loopback URL into `(SocketAddr, host_header)` supporting
/// `127.0.0.1`, `localhost`, and IPv6 `[::1]` (UI-11).
fn parse_loopback_target(url: &str) -> Option<(SocketAddr, String)> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (ip_str, rest, is_v6) = lower
        .strip_prefix("http://127.0.0.1:")
        .map(|r| ("127.0.0.1", r, false))
        .or_else(|| {
            lower
                .strip_prefix("http://localhost:")
                .map(|r| ("127.0.0.1", r, false))
        })
        .or_else(|| {
            lower
                .strip_prefix("http://[::1]:")
                .map(|r| ("[::1]", r, true))
        })?;
    let port_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let port_part = &rest[..port_end];
    if port_part.is_empty() || !port_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port_part.parse::<u16>().ok().filter(|&p| p > 0)?;
    let addr_str = format!("{}:{}", ip_str, port);
    let addr = addr_str.parse::<SocketAddr>().ok()?;
    let host_header = if is_v6 {
        format!("[::1]:{}", port)
    } else {
        format!("127.0.0.1:{}", port)
    };
    Some((addr, host_header))
}

/// Probes `http://<loopback>:<port>/api/health` with a short timeout (strictly loopback),
/// reading full multi-chunk responses up to 8 KiB (UI-11).
pub fn probe_loopback_health(server_url: Option<&str>) -> bool {
    let Some(url) = server_url else {
        return false;
    };
    let Some((addr, host_header)) = parse_loopback_target(url) else {
        return false;
    };
    let timeout = Duration::from_millis(250);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "GET /api/health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        host_header
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    const MAX_HEALTH_BYTES: usize = 8192;
    let mut response = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while response.len() < MAX_HEALTH_BYTES {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = MAX_HEALTH_BYTES - response.len();
                response.extend_from_slice(&chunk[..n.min(remaining)]);
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&response);
    let first_line = text.lines().next().unwrap_or("");
    let is_200 = first_line.contains(" 200 ");
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&text);
    is_200 && body.contains("ok")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn launch_config_rejects_non_loopback_server_url() {
        let args = vec![
            "atlas-desktop".to_string(),
            "--url".to_string(),
            "https://evil.example.com".to_string(),
        ];
        let cfg = LaunchConfig::from_args(&args);
        assert!(cfg.server_url.is_none());
    }

    #[test]
    fn launch_config_accepts_loopback_server_url() {
        let args = vec![
            "atlas-desktop".to_string(),
            "--url".to_string(),
            "http://127.0.0.1:8742".to_string(),
        ];
        let cfg = LaunchConfig::from_args(&args);
        assert_eq!(cfg.server_url.as_deref(), Some("http://127.0.0.1:8742"));
    }

    #[test]
    fn parse_loopback_target_supports_ipv6_loopback() {
        let parsed = parse_loopback_target("http://[::1]:8742");
        assert!(parsed.is_some());
        let (addr, host) = parsed.unwrap();
        assert_eq!(addr.port(), 8742);
        assert!(addr.ip().is_loopback());
        assert_eq!(host, "[::1]:8742");
    }

    #[test]
    fn probe_loopback_health_handles_multi_chunk_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback port");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 256];
                let _ = stream.read(&mut req_buf);
                // Send large headers (>512 bytes) in first write, body in second write
                let padding = "X-Pad: ".to_string() + &"a".repeat(600) + "\r\n";
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{}\r\n",
                    padding
                );
                let _ = stream.write_all(headers.as_bytes());
                let _ = stream.flush();
                let _ = stream.write_all(br#"{"status":"ok"}"#);
                let _ = stream.flush();
            }
        });
        let url = format!("http://127.0.0.1:{}", port);
        assert!(probe_loopback_health(Some(&url)));
        let _ = handle.join();
    }
}
