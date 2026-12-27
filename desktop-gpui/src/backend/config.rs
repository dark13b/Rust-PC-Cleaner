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
    pub ipc_pipe: Option<String>,
    pub focus_path: Option<String>,
    pub check_locks_path: Option<String>,
}

/// Validates a local Windows Named Pipe path for ATLAS zero-TCP IPC (`#96`).
/// Accepts only `\\.\pipe\atlas-ipc-<safe-chars>` with no traversal or control bytes.
pub fn validate_ipc_pipe_path(pipe: &str) -> Option<String> {
    let trimmed = pipe.trim();
    const PREFIX: &str = r"\\.\pipe\atlas-ipc-";
    if trimmed.len() <= PREFIX.len() || !trimmed.starts_with(PREFIX) {
        return None;
    }
    let suffix = &trimmed[PREFIX.len()..];
    if suffix.len() > 128
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        || suffix.contains("..")
    {
        return None;
    }
    Some(trimmed.to_string())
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
        if let Err(err) = ensure_writable_data_dir(&data_dir) {
            eprintln!(
                "atlas-desktop: warning: data_dir '{}' is not writable: {err}",
                data_dir.display()
            );
        }

        let server_url = args
            .windows(2)
            .find(|w| w[0] == "--url")
            .map(|w| w[1].clone())
            .filter(|u| validate_loopback_url(u).is_ok() || parse_loopback_target(u).is_some());

        let ipc_pipe = args
            .windows(2)
            .find(|w| w[0] == "--ipc-pipe")
            .and_then(|w| validate_ipc_pipe_path(&w[1]));

        let check_locks_path = args
            .windows(2)
            .find(|w| w[0] == "--check-locks")
            .map(|w| w[1].clone())
            .filter(|p| !p.trim().is_empty());

        let focus_path = args
            .windows(2)
            .find(|w| w[0] == "--focus-path")
            .map(|w| w[1].clone())
            .or_else(|| check_locks_path.clone());

        Self {
            data_dir,
            server_url,
            ipc_pipe,
            focus_path,
            check_locks_path,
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

static PIPE_HEALTH_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
fn wait_named_pipe_with_timeout(pipe_path: &str, timeout_ms: u32) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
    }
    let wide: Vec<u16> = pipe_path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 string and `WaitNamedPipeW` only reads it.
    unsafe { WaitNamedPipeW(wide.as_ptr(), timeout_ms) != 0 }
}

#[cfg(not(windows))]
fn wait_named_pipe_with_timeout(_pipe_path: &str, _timeout_ms: u32) -> bool {
    true
}

/// Probes `/api/health` over a local Windows Named Pipe (`#96`, zero TCP sockets)
/// with a bounded 300ms wait and single-flight guard so a stalled pipe cannot hang startup
/// or leak unbounded threads (B22).
pub fn probe_ipc_pipe_health(ipc_pipe: Option<&str>) -> bool {
    use std::sync::atomic::Ordering;
    let Some(raw) = ipc_pipe else {
        return false;
    };
    let Some(pipe_path) = validate_ipc_pipe_path(raw) else {
        return false;
    };
    const TOTAL_BUDGET: Duration = Duration::from_millis(300);
    let started = std::time::Instant::now();
    if !wait_named_pipe_with_timeout(&pipe_path, 150) {
        return false;
    }
    let remaining = TOTAL_BUDGET.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return false;
    }
    if PIPE_HEALTH_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let spawn_res = std::thread::Builder::new()
        .name("atlas-pipe-health".to_string())
        .spawn(move || {
            let ok = probe_ipc_pipe_health_blocking(&pipe_path);
            PIPE_HEALTH_IN_FLIGHT.store(false, Ordering::Release);
            let _ = tx.send(ok);
        });
    if spawn_res.is_err() {
        PIPE_HEALTH_IN_FLIGHT.store(false, Ordering::Release);
        return false;
    }
    rx.recv_timeout(remaining).unwrap_or(false)
}

fn probe_ipc_pipe_health_blocking(pipe_path: &str) -> bool {
    let Ok(mut pipe) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_path)
    else {
        return false;
    };
    let req = "GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if pipe.write_all(req.as_bytes()).is_err() || pipe.flush().is_err() {
        return false;
    }
    const MAX_HEALTH_BYTES: usize = 8192;
    let mut response = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while response.len() < MAX_HEALTH_BYTES {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = MAX_HEALTH_BYTES - response.len();
                response.extend_from_slice(&chunk[..n.min(remaining)]);
                if response.windows(4).any(|w| w == b"\r\n\r\n")
                    && String::from_utf8_lossy(&response).contains("ok")
                {
                    break;
                }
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

/// Prefers Named Pipe zero-TCP IPC when configured, falling back to loopback HTTP health check.
pub fn probe_backend_health(server_url: Option<&str>, ipc_pipe: Option<&str>) -> bool {
    if ipc_pipe.is_some() {
        return probe_ipc_pipe_health(ipc_pipe);
    }
    probe_loopback_health(server_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn launch_config_accepts_valid_ipc_pipe() {
        let args = vec![
            "atlas-desktop".to_string(),
            "--ipc-pipe".to_string(),
            r"\\.\pipe\atlas-ipc-testuser".to_string(),
        ];
        let cfg = LaunchConfig::from_args(&args);
        assert_eq!(
            cfg.ipc_pipe.as_deref(),
            Some(r"\\.\pipe\atlas-ipc-testuser")
        );
    }

    #[test]
    fn launch_config_accepts_check_locks_and_forwards_focus_path() {
        let args = vec![
            "atlas-desktop".to_string(),
            "--check-locks".to_string(),
            r"C:\Temp\locked.db".to_string(),
        ];
        let cfg = LaunchConfig::from_args(&args);
        assert_eq!(cfg.check_locks_path.as_deref(), Some(r"C:\Temp\locked.db"));
        assert_eq!(cfg.focus_path.as_deref(), Some(r"C:\Temp\locked.db"));
    }

    #[test]
    fn launch_config_rejects_invalid_ipc_pipe() {
        for bad in [
            r"\\server\pipe\atlas-ipc-foo",
            r"\\.\pipe\other-pipe",
            r"\\.\pipe\atlas-ipc-..\escape",
            r"\\.\pipe\atlas-ipc-",
        ] {
            let args = vec![
                "atlas-desktop".to_string(),
                "--ipc-pipe".to_string(),
                bad.to_string(),
            ];
            let cfg = LaunchConfig::from_args(&args);
            assert!(cfg.ipc_pipe.is_none(), "expected rejection for {bad}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn probe_ipc_pipe_health_roundtrips_local_named_pipe() {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
        const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
        const PIPE_WAIT: u32 = 0x0000_0000;
        const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
        const INVALID_HANDLE_VALUE: *mut core::ffi::c_void = -1isize as *mut core::ffi::c_void;

        #[link(name = "kernel32")]
        extern "system" {
            fn CreateNamedPipeW(
                lp_name: *const u16,
                dw_open_mode: u32,
                dw_pipe_mode: u32,
                n_max_instances: u32,
                n_out_buffer_size: u32,
                n_in_buffer_size: u32,
                n_default_time_out: u32,
                lp_security_attributes: *const core::ffi::c_void,
            ) -> *mut core::ffi::c_void;
            fn ConnectNamedPipe(
                h_named_pipe: *mut core::ffi::c_void,
                lp_overlapped: *mut core::ffi::c_void,
            ) -> i32;
            fn ReadFile(
                h_file: *mut core::ffi::c_void,
                lp_buffer: *mut u8,
                n_number_of_bytes_to_read: u32,
                lp_number_of_bytes_read: *mut u32,
                lp_overlapped: *mut core::ffi::c_void,
            ) -> i32;
            fn WriteFile(
                h_file: *mut core::ffi::c_void,
                lp_buffer: *const u8,
                n_number_of_bytes_to_write: u32,
                lp_number_of_bytes_written: *mut u32,
                lp_overlapped: *mut core::ffi::c_void,
            ) -> i32;
            fn FlushFileBuffers(h_file: *mut core::ffi::c_void) -> i32;
            fn DisconnectNamedPipe(h_named_pipe: *mut core::ffi::c_void) -> i32;
            fn CloseHandle(h_object: *mut core::ffi::c_void) -> i32;
        }

        let pipe_name = format!(r"\\.\pipe\atlas-ipc-gpui-test-{}", std::process::id());
        let wide: Vec<u16> = OsStr::new(&pipe_name)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let handle = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                1000,
                ptr::null(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE, "CreateNamedPipeW failed");
        let handle_addr = handle as usize;

        let server = std::thread::spawn(move || {
            let handle = handle_addr as *mut core::ffi::c_void;
            let _ = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) };
            let mut buf = [0u8; 256];
            let mut read = 0u32;
            let _ = unsafe {
                ReadFile(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    ptr::null_mut(),
                )
            };
            let req = String::from_utf8_lossy(&buf[..read as usize]);
            assert!(req.starts_with("GET /api/health HTTP/1.1"));
            let resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}";
            let mut written = 0u32;
            let _ = unsafe {
                WriteFile(
                    handle,
                    resp.as_ptr(),
                    resp.len() as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            unsafe {
                FlushFileBuffers(handle);
                DisconnectNamedPipe(handle);
                CloseHandle(handle);
            }
        });

        assert!(probe_backend_health(None, Some(&pipe_name)));
        server.join().expect("pipe server thread panicked");
    }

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
