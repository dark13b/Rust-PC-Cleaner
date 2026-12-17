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
            .filter(|u| validate_loopback_url(u).is_ok());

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

/// Probes `http://127.0.0.1:<port>/api/health` with a short timeout (strictly loopback).
pub fn probe_loopback_health(server_url: Option<&str>) -> bool {
    let Some(url) = server_url else {
        return false;
    };
    if validate_loopback_url(url).is_err() {
        return false;
    }
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| lower.strip_prefix("http://localhost:"));
    let Some(rest) = rest else {
        return false;
    };
    let port_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Ok(port) = rest[..port_end].parse::<u16>() else {
        return false;
    };
    let Ok(addr) = format!("127.0.0.1:{}", port).parse::<SocketAddr>() else {
        return false;
    };
    let timeout = Duration::from_millis(250);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        port
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let text = String::from_utf8_lossy(&buf[..n]);
    text.contains("200 OK") && text.contains("ok")
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
