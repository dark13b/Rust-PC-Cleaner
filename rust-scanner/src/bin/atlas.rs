use atlas_scanner::collectors::collect_system_bootstrap;
use atlas_scanner::paths::{
    atomic_write_json, ensure_writable_data_dir, is_portable_mode, resolve_data_dir_path,
    safe_read_json, set_portable_mode,
};
use atlas_scanner::server::{
    build_router, compute_health_proof, compute_issue_bootstrap_proof, spawn_usn_delta_producer,
    AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8742;
const INSTANCE_LOCK_FILE: &str = "instance.lock";

#[derive(Serialize, Deserialize)]
struct InstanceLock {
    pid: u32,
    port: u16,
    secret_protected_hex: String,
}

fn open_url_in_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let exe = atlas_scanner::platform::resolve_system32_exe("rundll32.exe");
        let mut c = Command::new(exe);
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open default browser for '{}': {}", url, e))
}

#[cfg(target_os = "windows")]
fn has_console_window() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> *mut core::ffi::c_void;
    }
    unsafe { !GetConsoleWindow().is_null() }
}

#[cfg(not(target_os = "windows"))]
fn has_console_window() -> bool {
    true
}

#[cfg(target_os = "windows")]
fn show_windows_error_dialog(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let title_w: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let msg_w: Vec<u16> = OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn report_fatal_startup_error(title: &str, message: &str) -> ! {
    eprintln!("{title}: {message}");
    #[cfg(target_os = "windows")]
    if !has_console_window() {
        show_windows_error_dialog(title, message);
    }
    std::process::exit(1);
}

fn append_bootstrap_fragment(url: &str, nonce: &str) -> String {
    if url.contains('#') {
        format!("{url}&atlas-bootstrap={nonce}")
    } else {
        format!("{url}#atlas-bootstrap={nonce}")
    }
}

fn append_query_param(url: &str, key: &str, value: &str) -> String {
    let (before_hash, hash_part) = match url.split_once('#') {
        Some((b, h)) => (b, Some(h)),
        None => (url, None),
    };
    let sep = if before_hash.contains('?') { '&' } else { '?' };
    let base = if before_hash.ends_with('/') || before_hash.contains('?') {
        format!("{before_hash}{sep}{key}={value}")
    } else {
        format!("{before_hash}/{sep}{key}={value}")
    };
    match hash_part {
        Some(h) => format!("{base}#{h}"),
        None => base,
    }
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{:02x}", b);
    }
    out
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let s = hex.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let (chunks, _) = s.as_bytes().as_chunks::<2>();
    for chunk in chunks {
        let pair = std::str::from_utf8(chunk).ok()?;
        let byte = u8::from_str_radix(pair, 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

#[cfg(target_os = "windows")]
fn protect_lock_secret(plaintext: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return None;
    }
    let encrypted =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut core::ffi::c_void);
    }
    Some(encrypted)
}

#[cfg(target_os = "windows")]
fn unprotect_lock_secret(ciphertext: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return None;
    }
    let plain =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut core::ffi::c_void);
    }
    Some(plain)
}

#[cfg(not(target_os = "windows"))]
fn protect_lock_secret(plaintext: &[u8]) -> Option<Vec<u8>> {
    Some(plaintext.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn unprotect_lock_secret(ciphertext: &[u8]) -> Option<Vec<u8>> {
    Some(ciphertext.to_vec())
}

fn write_instance_lock(data_dir: &Path, port: u16, secret: &str) {
    let Some(protected) = protect_lock_secret(secret.as_bytes()) else {
        return;
    };
    let lock = InstanceLock {
        pid: std::process::id(),
        port,
        secret_protected_hex: bytes_to_hex(&protected),
    };
    if let Ok(val) = serde_json::to_value(&lock) {
        let lock_path = data_dir.join(INSTANCE_LOCK_FILE);
        let _ = atomic_write_json(&lock_path, &val);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));
        }
    }
}

struct InstanceLockGuard {
    lock_path: PathBuf,
    pid: u32,
}

impl Drop for InstanceLockGuard {
    fn drop(&mut self) {
        if let Some(val) = safe_read_json(&self.lock_path) {
            if val.get("pid").and_then(|v| v.as_u64()) == Some(u64::from(self.pid)) {
                let _ = fs::remove_file(&self.lock_path);
            }
        }
    }
}

fn read_http_response_json(mut stream: StdTcpStream) -> Option<(String, Value)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while buf.len() < 8192 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status_line = head.lines().next()?.to_string();
    let parsed: Value = serde_json::from_str(body.trim()).ok()?;
    Some((status_line, parsed))
}

/// Verifies an existing ATLAS instance using the DPAPI-protected `instance.lock` secret and
/// a fresh CSPRNG HMAC challenge to `/api/health?challenge=...` (prevents port squatting /
/// desktop window hijacking by unrelated or malicious local processes).
/// When `expected_port` is `None` (no explicit `--port`), probes `lock.port` directly so
/// single-instance focus works reliably even when the running instance auto-picked 8743+.
async fn verify_existing_atlas_instance(
    data_dir: PathBuf,
    expected_port: Option<u16>,
) -> Option<(u16, String)> {
    tokio::task::spawn_blocking(move || {
        let lock_val = safe_read_json(&data_dir.join(INSTANCE_LOCK_FILE))?;
        let lock: InstanceLock = serde_json::from_value(lock_val).ok()?;
        if lock.port == 0 {
            return None;
        }
        if let Some(port) = expected_port {
            if lock.port != port {
                return None;
            }
        }
        let target_port = lock.port;
        let protected = hex_to_bytes(&lock.secret_protected_hex)?;
        let secret_bytes = unprotect_lock_secret(&protected)?;
        let secret = String::from_utf8(secret_bytes).ok()?;

        let mut challenge_bytes = [0u8; 16];
        getrandom::getrandom(&mut challenge_bytes).ok()?;
        let challenge = bytes_to_hex(&challenge_bytes);
        let expected_proof = compute_health_proof(&secret, &challenge);

        let addr: SocketAddr = format!("{}:{}", DEFAULT_HOST, target_port).parse().ok()?;
        let timeout = Duration::from_millis(500);
        let mut stream = StdTcpStream::connect_timeout(&addr, timeout).ok()?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let req = format!(
            "GET /api/health?challenge={} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            challenge, addr
        );
        stream.write_all(req.as_bytes()).ok()?;

        let (status_line, json_body) = read_http_response_json(stream)?;
        if !status_line.contains("200")
            || json_body.get("status").and_then(Value::as_str) != Some("ok")
        {
            return None;
        }
        let proof = json_body.get("proof").and_then(Value::as_str)?;
        let matches = proof.len() == expected_proof.len()
            && bool::from(proof.as_bytes().ct_eq(expected_proof.as_bytes()));
        if matches {
            Some((target_port, secret))
        } else {
            None
        }
    })
    .await
    .ok()
    .flatten()
}

#[derive(Debug, PartialEq, Eq)]
enum NonceRequestOutcome {
    Issued(String),
    ElevatedForbidden,
    Failed,
}

#[derive(Debug)]
enum WindowLifecycleEvent {
    Closed,
    DelegatedOrFallback,
    LaunchFailed(String),
}

/// Requests a fresh single-use bootstrap nonce from a verified running ATLAS instance.
async fn request_existing_instance_nonce(port: u16, secret: String) -> NonceRequestOutcome {
    tokio::task::spawn_blocking(move || {
        let Some(ts) = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
        else {
            return NonceRequestOutcome::Failed;
        };
        let proof = compute_issue_bootstrap_proof(&secret, ts);
        let Ok(addr) = format!("{}:{}", DEFAULT_HOST, port).parse::<SocketAddr>() else {
            return NonceRequestOutcome::Failed;
        };
        let timeout = Duration::from_millis(500);
        let Ok(mut stream) = StdTcpStream::connect_timeout(&addr, timeout) else {
            return NonceRequestOutcome::Failed;
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let req = format!(
            "POST /api/auth/issue-bootstrap HTTP/1.1\r\nHost: {}\r\nOrigin: http://{}\r\nX-Atlas-Instance-Proof: {}.{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            addr, addr, ts, proof
        );
        if stream.write_all(req.as_bytes()).is_err() {
            return NonceRequestOutcome::Failed;
        }

        let Some((status_line, json_body)) = read_http_response_json(stream) else {
            return NonceRequestOutcome::Failed;
        };
        if status_line.contains("403") {
            return NonceRequestOutcome::ElevatedForbidden;
        }
        if !status_line.contains("200") {
            return NonceRequestOutcome::Failed;
        }
        match json_body.get("nonce").and_then(Value::as_str) {
            Some(nonce) => NonceRequestOutcome::Issued(nonce.to_string()),
            None => NonceRequestOutcome::Failed,
        }
    })
    .await
    .unwrap_or(NonceRequestOutcome::Failed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowExitDecision {
    Closed,
    Delegated,
    FallbackBrowser,
}

const EDGE_DELEGATION_GRACE: Duration = Duration::from_secs(3);
const EDGE_SLOW_DELEGATION_MAX: Duration = Duration::from_secs(10);

fn classify_window_exit(
    elapsed: Duration,
    exit_ok: bool,
    nonce_still_pending: bool,
    is_gpui: bool,
) -> WindowExitDecision {
    if elapsed < EDGE_DELEGATION_GRACE {
        if !exit_ok && nonce_still_pending {
            WindowExitDecision::FallbackBrowser
        } else {
            // Existing Edge/Chrome process adopted the window cleanly (or already consumed the nonce).
            WindowExitDecision::Delegated
        }
    } else if exit_ok && !is_gpui && elapsed < EDGE_SLOW_DELEGATION_MAX && nonce_still_pending {
        // Slow HDD/AV Edge Startup Boost delegation: launcher process exited before the delegated
        // browser window even fetched/consumed the bootstrap nonce. Keep the server alive!
        WindowExitDecision::Delegated
    } else {
        WindowExitDecision::Closed
    }
}

fn parse_adb_scan_arg(args: &[String]) -> Option<Result<String, String>> {
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--adb-scan" {
            let Some(val) = args.get(i + 1) else {
                return Some(Err("Usage: atlas --adb-scan <device-serial>".to_string()));
            };
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Some(Err("Usage: atlas --adb-scan <device-serial>".to_string()));
            }
            return Some(Ok(trimmed.to_string()));
        } else if let Some(rest) = a.strip_prefix("--adb-scan=") {
            let trimmed = rest.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Some(Err("Usage: atlas --adb-scan=<device-serial>".to_string()));
            }
            return Some(Ok(trimmed.to_string()));
        }
        i += 1;
    }
    None
}

fn parse_explicit_port(args: &[String], env_port: Option<&str>) -> Option<u16> {
    args.windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse::<u16>().ok())
        .or_else(|| {
            args.iter().find_map(|a| {
                a.strip_prefix("--port=")
                    .and_then(|v| v.parse::<u16>().ok())
            })
        })
        .or_else(|| env_port.and_then(|v| v.trim().parse::<u16>().ok()))
}

fn parse_server_data_dir_arg(args: &[String]) -> Result<Option<PathBuf>, String> {
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--data-dir" {
            let Some(val) = args.get(i + 1) else {
                return Err("Flag --data-dir requires a path value".to_string());
            };
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Err(format!("Invalid path value for --data-dir: '{}'", val));
            }
            return Ok(Some(PathBuf::from(trimmed)));
        } else if let Some(rest) = a.strip_prefix("--data-dir=") {
            let trimmed = rest.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Err(format!("Invalid path value for --data-dir: '{}'", rest));
            }
            return Ok(Some(PathBuf::from(trimmed)));
        }
        i += 1;
    }
    Ok(None)
}

fn parse_flag_value(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let eq_prefix = format!("{flag}=");
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == flag {
            let Some(val) = args.get(i + 1) else {
                return Err(format!("Flag {flag} requires a value"));
            };
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Err(format!("Invalid value for {flag}: '{val}'"));
            }
            return Ok(Some(trimmed.to_string()));
        } else if let Some(rest) = a.strip_prefix(&eq_prefix) {
            let trimmed = rest.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Err(format!("Invalid value for {flag}: '{rest}'"));
            }
            return Ok(Some(trimmed.to_string()));
        }
        i += 1;
    }
    Ok(None)
}

fn main() {
    // P1 #100: Lock DLL search order & apply Win32 process mitigations at earliest entry.
    let _ = atlas_scanner::platform::harden_windows_process();

    let args: Vec<String> = env::args().collect();

    // #93: Read-only elevated MFT/USN helper mode (never binds HTTP).
    if let Some(pipe_name) = parse_flag_value(&args, "--mft-helper-pipe").unwrap_or_else(|e| {
        eprintln!("Error: {e}");
        std::process::exit(2);
    }) {
        let owner_sid = match parse_flag_value(&args, "--owner-sid") {
            Ok(Some(sid)) if sid.starts_with("S-1-") => sid,
            Ok(Some(sid)) => {
                eprintln!("Error: --owner-sid must be a valid Windows SID starting with 'S-1-' (got '{sid}')");
                std::process::exit(2);
            }
            Ok(None) => {
                eprintln!("Error: --mft-helper-pipe requires explicit --owner-sid <S-1-...>");
                std::process::exit(2);
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(2);
            }
        };
        if let Err(e) =
            atlas_scanner::platform::mft_helper::run_mft_helper_pipe_server(&pipe_name, &owner_sid)
        {
            eprintln!("MFT helper error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let cli_args = if args.len() > 1 { &args[1..] } else { &[] };
    if atlas_scanner::cli::is_cli_invocation(cli_args) {
        let code = atlas_scanner::cli::run_cli_from_args(cli_args);
        std::process::exit(code);
    }
    if let Some(pos) = args.iter().position(|a| a == "--bench") {
        let target = args
            .get(pos + 1)
            .filter(|a| !a.starts_with('-'))
            .map(String::as_str)
            .unwrap_or("C:\\");
        let report = atlas_scanner::scanner::benchmark_drive(target);
        println!("{}", report.format_report());
        return;
    }

    // Explorer Context Menu CLI hooks (#56)
    if args.iter().any(|a| a == "--register-context-menu") {
        let exe = env::current_exe().unwrap_or_else(|e| {
            eprintln!("Failed to resolve current executable path: {}", e);
            std::process::exit(1);
        });
        match atlas_scanner::platform::context_menu::register_context_menu(&exe) {
            Ok(status) => {
                println!(
                    "Registered Windows Explorer context menu '{}' at {}",
                    status.label, status.registry_path
                );
                return;
            }
            Err(e) => {
                eprintln!("Failed to register context menu: {}", e);
                std::process::exit(1);
            }
        }
    }
    if args.iter().any(|a| a == "--unregister-context-menu") {
        match atlas_scanner::platform::context_menu::unregister_context_menu() {
            Ok(_) => {
                println!("Removed Windows Explorer context menu entries (zero leftover keys).");
                return;
            }
            Err(e) => {
                eprintln!("Failed to unregister context menu: {}", e);
                std::process::exit(1);
            }
        }
    }

    // Android ADB Companion CLI hooks (#68)
    if args.iter().any(|a| a == "--adb-devices") {
        match atlas_scanner::adb::list_adb_devices() {
            Ok(devices) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&devices).unwrap_or_else(|_| "[]".to_string())
                );
                return;
            }
            Err(e) => {
                eprintln!("ADB error: {}", e);
                std::process::exit(1);
            }
        }
    }
    if let Some(serial_res) = parse_adb_scan_arg(&args) {
        let serial = match serial_res {
            Ok(s) => s,
            Err(usage) => {
                eprintln!("{usage}");
                std::process::exit(2);
            }
        };
        match atlas_scanner::adb::scan_android_storage(&serial) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
                );
                return;
            }
            Err(e) => {
                eprintln!("ADB scan error: {}", e);
                std::process::exit(1);
            }
        }
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            report_fatal_startup_error(
                "ATLAS Startup Error",
                &format!("Failed to initialize async runtime: {}", e),
            );
        }
    };
    rt.block_on(run_server_main(args));
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn spawn_atlas_tray_with_actions(
    tooltip: &str,
    tray_url: String,
    tray_data_dir: PathBuf,
    tray_state: Arc<AppState>,
    desktop_mode: bool,
    prefer_gpui: bool,
    quit_tx: tokio::sync::oneshot::Sender<()>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let quit_slot = std::sync::Mutex::new(Some(quit_tx));
    atlas_scanner::platform::tray::spawn_windows_tray(tooltip, move |action| match action {
        atlas_scanner::platform::tray::TrayAction::OpenDashboard => {
            let nonce = tray_state.issue_bootstrap_nonce();
            let authed_url = append_bootstrap_fragment(&tray_url, &nonce);
            let dd = tray_data_dir.clone();
            std::thread::spawn(move || {
                if desktop_mode {
                    if let Err(e) = atlas_scanner::platform::desktop::launch_desktop_window(
                        &authed_url,
                        &dd,
                        prefer_gpui,
                        None,
                    ) {
                        eprintln!(
                            "Tray desktop launch failed ({}); falling back to browser...",
                            e
                        );
                        if let Err(fb) = open_url_in_browser(&authed_url) {
                            eprintln!("Tray browser fallback failed: {}", fb);
                        }
                    }
                } else if let Err(e) = open_url_in_browser(&authed_url) {
                    eprintln!("Tray browser launch failed: {}", e);
                }
            });
        }
        atlas_scanner::platform::tray::TrayAction::QuickScan => {
            {
                let mut st = tray_state
                    .scan_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if st.running {
                    return;
                }
                tray_state
                    .scan_cancel
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                st.running = true;
                st.category = Some("storage".to_string());
                st.started_at = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_secs_f64());
                st.finished_at = None;
                st.last_exit_code = None;
                st.last_error = None;
                st.cancelled = false;
                st.log_tail = vec!["Starting tray quick storage scan...".to_string()];
            }
            let dd = tray_data_dir.clone();
            let scan_state_ref = Arc::clone(&tray_state);
            std::thread::spawn(move || {
                struct TrayScanGuard(Arc<AppState>, bool);
                impl Drop for TrayScanGuard {
                    fn drop(&mut self) {
                        if !self.1 {
                            let mut st =
                                self.0.scan_state.lock().unwrap_or_else(|e| e.into_inner());
                            st.running = false;
                            st.finished_at = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .ok()
                                .map(|d| d.as_secs_f64());
                            st.last_exit_code = Some(1);
                            st.last_error =
                                Some("Tray quick scan aborted unexpectedly".to_string());
                        }
                    }
                }
                let mut guard = TrayScanGuard(Arc::clone(&scan_state_ref), false);
                let res = atlas_scanner::scanner::run_storage_scan_with_cancel(
                    &dd,
                    Some(Arc::clone(&scan_state_ref.scan_cancel)),
                    |_| {},
                );
                let mut st = scan_state_ref
                    .scan_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let was_cancelled = scan_state_ref
                    .scan_cancel
                    .load(std::sync::atomic::Ordering::Acquire);
                st.running = false;
                st.cancelled = was_cancelled;
                st.finished_at = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .ok()
                    .map(|d| d.as_secs_f64());
                if was_cancelled {
                    st.last_exit_code = Some(130);
                    st.last_error = Some("Scan cancelled by user".to_string());
                } else {
                    match res {
                        Ok(()) => {
                            st.last_exit_code = Some(0);
                            st.last_error = None;
                        }
                        Err(err) => {
                            st.last_exit_code = Some(1);
                            st.last_error = Some(err);
                        }
                    }
                }
                guard.1 = true;
            });
        }
        atlas_scanner::platform::tray::TrayAction::CheckGrowthNow => {
            // Never block Win32 wnd_proc: run growth evaluation + Toast on a background thread.
            let dd = tray_data_dir.clone();
            let base_u = tray_url.clone();
            let st_ref = Arc::clone(&tray_state);
            std::thread::spawn(move || {
                let settings = atlas_scanner::settings::load_settings(&dd);
                let nonce = st_ref.issue_notification_bootstrap_nonce();
                let report = atlas_scanner::platform::tray::evaluate_growth_alert_with_nonce(
                    &dd,
                    settings.tray_alert_threshold_gb as f64,
                    &base_u,
                    Some(&nonce),
                );
                if let Err(err) = atlas_scanner::platform::tray::send_growth_toast(&report) {
                    eprintln!("Tray growth check toast failed: {}", err);
                }
            });
        }
        atlas_scanner::platform::tray::TrayAction::Quit => {
            if let Ok(mut guard) = quit_slot.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(());
                }
            }
        }
    })
}

async fn focus_existing_atlas_instance(
    port: u16,
    instance_secret: String,
    focus_path: Option<&str>,
    no_browser: bool,
    desktop_mode: bool,
    prefer_gpui: bool,
    data_dir: &Path,
) {
    let base_url = format!("http://{}:{}", DEFAULT_HOST, port);
    let existing_url = match focus_path {
        Some(fp) => atlas_scanner::platform::context_menu::build_focus_dashboard_url(&base_url, fp),
        None => base_url.clone(),
    };
    println!(
        "ATLAS is already running at {} — focusing window...",
        existing_url
    );
    let launch_existing = match request_existing_instance_nonce(port, instance_secret).await {
        NonceRequestOutcome::Issued(nonce) => append_bootstrap_fragment(&existing_url, &nonce),
        NonceRequestOutcome::ElevatedForbidden => {
            eprintln!(
                "Note: The running ATLAS instance is elevated (Administrator); bootstrap nonce minting is locked down for security. Opening with ?auth_hint=elevated — switch to your existing elevated ATLAS window to continue."
            );
            append_query_param(&existing_url, "auth_hint", "elevated")
        }
        NonceRequestOutcome::Failed => existing_url,
    };
    if !no_browser {
        if desktop_mode {
            if let Err(err) = atlas_scanner::platform::desktop::launch_desktop_window(
                &launch_existing,
                data_dir,
                prefer_gpui,
                focus_path,
            ) {
                eprintln!(
                    "Desktop window launch failed ({}); falling back to default browser...",
                    err
                );
                if let Err(fb_err) = open_url_in_browser(&launch_existing) {
                    eprintln!("Default browser fallback failed: {}", fb_err);
                }
            }
        } else if let Err(err) = open_url_in_browser(&launch_existing) {
            eprintln!("Browser launch failed: {}", err);
        }
    }
}

async fn run_server_main(args: Vec<String>) {
    let no_browser = args.iter().any(|a| a == "--no-browser");
    let portable = args.iter().any(|a| a == "--portable") || is_portable_mode();
    if portable {
        set_portable_mode(true);
    }
    let data_dir_override = match parse_server_data_dir_arg(&args) {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(2);
        }
    };
    let data_dir = data_dir_override.unwrap_or_else(|| resolve_data_dir_path(portable));
    if let Err(e) = ensure_writable_data_dir(&data_dir) {
        report_fatal_startup_error("ATLAS Data Directory Error", &e.to_string());
    }

    // Reconcile any stale/interrupted operation receipts once at startup.
    let reconciled = atlas_scanner::action::reconcile_stale_receipts(&data_dir);
    if reconciled > 0 {
        eprintln!(
            "Warning: reconciled {} stale operation receipt(s) from a previous interrupted run.",
            reconciled
        );
    }

    let tray_mode = args.iter().any(|a| a == "--tray");
    let ipc_only = args.iter().any(|a| a == "--ipc-only");
    let ipc_pipe_override = match parse_flag_value(&args, "--ipc-pipe") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(2);
        }
    };
    let prefer_gpui = args.iter().any(|a| a == "--gpui");
    let desktop_mode = !args.iter().any(|a| a == "--browser");

    // #93: Configure optional unprivileged MFT helper proxy if specified via env.
    if let Ok(helper_pipe) = env::var("ATLAS_MFT_HELPER_PIPE") {
        let trimmed = helper_pipe.trim();
        if !trimmed.is_empty() {
            atlas_scanner::mft::set_mft_helper_pipe(Some(trimmed.to_string()));
        }
    }

    // #96: Zero-TCP Named Pipe IPC server mode (never calls TcpListener::bind).
    if ipc_only {
        let pipe_name = ipc_pipe_override
            .unwrap_or_else(atlas_scanner::server::ipc_pipe::default_ipc_pipe_name);
        if !data_dir.join("summary.json").exists() {
            let dd = data_dir.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = collect_system_bootstrap(&dd, &|line| println!("{}", line));
            })
            .await;
        }
        let state = AppState::new("127.0.0.1".to_string(), 80, data_dir.clone());
        let _usn_producer = spawn_usn_delta_producer(Arc::clone(&state));
        println!("ATLAS IPC-only Named Pipe server listening on {pipe_name} (zero TCP sockets)");
        let shutdown = async {
            let _ = tokio::signal::ctrl_c().await;
            println!("\nShutting down ATLAS IPC pipe server cleanly...");
        };
        if let Err(e) =
            atlas_scanner::server::ipc_pipe::serve_ipc_pipe(&pipe_name, state, shutdown).await
        {
            report_fatal_startup_error("ATLAS IPC Server Error", &e);
        }
        return;
    }

    // #93: Refuse to bind HTTP axum while elevated unless explicitly overridden.
    let allow_elevated = env::var("ATLAS_ALLOW_ELEVATED_SERVER").ok();
    if atlas_scanner::platform::mft_helper::should_refuse_elevated_http_server(
        atlas_scanner::mft::is_elevated(),
        allow_elevated.as_deref(),
    ) {
        report_fatal_startup_error(
            "ATLAS Security Policy",
            "Refusing to start the HTTP/UI server while elevated (Administrator). Run ATLAS normally without elevation (or use --mft-helper-pipe for read-only MFT access). Set ATLAS_ALLOW_ELEVATED_SERVER=1 only to override explicitly.",
        );
    }
    let focus_path: Option<String> = args
        .windows(2)
        .find(|w| w[0] == "--focus-path")
        .map(|w| w[1].clone())
        .or_else(|| {
            args.iter()
                .find_map(|a| a.strip_prefix("--focus-path=").map(str::to_string))
        });

    let env_port = env::var("ATLAS_PORT").ok();
    let explicit_port = parse_explicit_port(&args, env_port.as_deref());
    let requested_port: u16 = explicit_port.unwrap_or(DEFAULT_PORT);

    // When `--port` / `ATLAS_PORT` was not explicitly passed, probe `lock.port` from
    // `instance.lock` first so single-instance focus works even when the running instance
    // auto-picked a fallback port (e.g. 8743 when 8742 was occupied by another app).
    if explicit_port.is_none() {
        if let Some((running_port, instance_secret)) =
            verify_existing_atlas_instance(data_dir.clone(), None).await
        {
            focus_existing_atlas_instance(
                running_port,
                instance_secret,
                focus_path.as_deref(),
                no_browser,
                desktop_mode,
                prefer_gpui,
                &data_dir,
            )
            .await;
            return;
        }
    }

    // Bind localhost only: try requested port, verify existing ATLAS via HMAC handshake,
    // or auto-pick an unused localhost port (never trust an unauthenticated port squatter).
    let listener = match TcpListener::bind((DEFAULT_HOST, requested_port)).await {
        Ok(l) => l,
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            if let Some((running_port, instance_secret)) =
                verify_existing_atlas_instance(data_dir.clone(), explicit_port).await
            {
                focus_existing_atlas_instance(
                    running_port,
                    instance_secret,
                    focus_path.as_deref(),
                    no_browser,
                    desktop_mode,
                    prefer_gpui,
                    &data_dir,
                )
                .await;
                return;
            }
            let mut bound: Option<TcpListener> = None;
            for p in 8743..=8752u16 {
                if let Ok(l) = TcpListener::bind((DEFAULT_HOST, p)).await {
                    bound = Some(l);
                    break;
                }
            }
            match bound {
                Some(l) => l,
                None => match TcpListener::bind((DEFAULT_HOST, 0)).await {
                    Ok(l) => l,
                    Err(bind_err) => {
                        report_fatal_startup_error(
                            "ATLAS Network Error",
                            &format!(
                                "Failed to bind any localhost port on {}: {}",
                                DEFAULT_HOST, bind_err
                            ),
                        );
                    }
                },
            }
        }
        Err(e) => {
            report_fatal_startup_error(
                "ATLAS Network Error",
                &format!("Failed to bind {}:{}: {}", DEFAULT_HOST, requested_port, e),
            );
        }
    };

    let actual_port = listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(requested_port);
    let url = format!("http://{}:{}", DEFAULT_HOST, actual_port);

    // Instant first-run bootstrap (<500ms) if summary.json is missing
    if !data_dir.join("summary.json").exists() {
        let dd = data_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = collect_system_bootstrap(&dd, &|line| println!("{}", line));
        })
        .await;
    }

    println!("================================================================");
    println!(
        "  ATLAS — Personal Computer Intelligence Center (v{})",
        env!("CARGO_PKG_VERSION")
    );
    println!("================================================================");
    println!("  Dashboard URL : {}", url);
    println!("  Auth Launch   : Use the ATLAS window or re-run `atlas` (direct browser tabs require a launch session)");
    println!("  Data Dir      : {}", data_dir.display());
    println!("  Binding       : Localhost-only (127.0.0.1)");
    println!("  Quit          : Press Ctrl+C");
    println!("================================================================");

    let state = AppState::new(DEFAULT_HOST.to_string(), actual_port, data_dir.clone());
    write_instance_lock(&data_dir, actual_port, state.instance_secret());
    let _instance_lock_guard = InstanceLockGuard {
        lock_path: data_dir.join(INSTANCE_LOCK_FILE),
        pid: std::process::id(),
    };
    let _usn_producer = spawn_usn_delta_producer(Arc::clone(&state));
    let app = build_router(Arc::clone(&state));

    let base_launch_url = match focus_path.as_deref() {
        Some(fp) => atlas_scanner::platform::context_menu::build_focus_dashboard_url(&url, fp),
        None => url.clone(),
    };

    let (tray_shutdown_tx, mut tray_shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    if tray_mode {
        println!("  Tray Mode     : Active (opt-in read-only growth monitor)");
        let tray_url = url.clone();
        let tray_data_dir = data_dir.clone();
        let tray_state = Arc::clone(&state);

        // Scheduled read-only snapshot growth alert task (never deletes anything; offloaded via spawn_blocking)
        let sched_url = url.clone();
        let sched_dir = data_dir.clone();
        let sched_state = Arc::clone(&state);
        tokio::spawn(async move {
            loop {
                let dd_cfg = sched_dir.clone();
                let settings = tokio::task::spawn_blocking(move || {
                    atlas_scanner::settings::load_settings(&dd_cfg)
                })
                .await
                .unwrap_or_default();
                let interval_secs = (settings.tray_alert_interval_hours as u64).max(1) * 3600;
                tokio::time::sleep(Duration::from_secs(interval_secs)).await;
                if settings.tray_alerts_enabled {
                    let dd_eval = sched_dir.clone();
                    let base_u = sched_url.clone();
                    let st_eval = Arc::clone(&sched_state);
                    let threshold = settings.tray_alert_threshold_gb as f64;
                    let res = tokio::task::spawn_blocking(move || {
                        let mut report = atlas_scanner::platform::tray::evaluate_growth_alert(
                            &dd_eval, threshold, &base_u,
                        );
                        if report.triggered {
                            let nonce = st_eval.issue_notification_bootstrap_nonce();
                            report.dashboard_url =
                                atlas_scanner::platform::tray::build_growth_dashboard_url(
                                    &base_u,
                                    Some(&nonce),
                                );
                            if let Err(err) =
                                atlas_scanner::platform::tray::send_growth_toast(&report)
                            {
                                eprintln!("Scheduled growth alert toast failed: {}", err);
                            }
                        }
                    })
                    .await;
                    if let Err(err) = res {
                        eprintln!("Scheduled growth alert task failed: {}", err);
                    }
                }
            }
        });

        #[cfg(target_os = "windows")]
        {
            if let Err(err) = spawn_atlas_tray_with_actions(
                "ATLAS — Storage Guardian",
                tray_url,
                tray_data_dir,
                tray_state,
                desktop_mode,
                prefer_gpui,
                tray_shutdown_tx,
            ) {
                eprintln!("Warning: failed to initialize Windows system tray: {}", err);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (tray_shutdown_tx, tray_url, tray_data_dir, tray_state);
        }
    } else {
        drop(tray_shutdown_tx);
    }

    let (window_shutdown_tx, mut window_shutdown_rx) =
        tokio::sync::oneshot::channel::<WindowLifecycleEvent>();
    let monitor_desktop_window = !no_browser && !tray_mode && desktop_mode;

    if !no_browser && !tray_mode {
        let nonce = state.issue_bootstrap_nonce();
        let open_url = append_bootstrap_fragment(&base_launch_url, &nonce);
        let dd = data_dir.clone();
        let fp = focus_path.clone();
        let state_for_window = Arc::clone(&state);
        let launch_nonce = nonce.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if desktop_mode {
                match atlas_scanner::platform::desktop::launch_desktop_window_with_child(
                    &open_url,
                    &dd,
                    prefer_gpui,
                    fp.as_deref(),
                ) {
                    Ok((info, Some(mut child))) => {
                        let launched_at = std::time::Instant::now();
                        let fallback_url = open_url.clone();
                        let is_gpui = info.runtime_name.to_ascii_lowercase().contains("gpui");
                        let _ = tokio::task::spawn_blocking(move || {
                            let wait_res = child.wait();
                            let elapsed = launched_at.elapsed();
                            let exit_ok = wait_res.map(|st| st.success()).unwrap_or(false);
                            let nonce_still_pending =
                                state_for_window.is_bootstrap_nonce_pending(&launch_nonce);
                            match classify_window_exit(
                                elapsed,
                                exit_ok,
                                nonce_still_pending,
                                is_gpui,
                            ) {
                                WindowExitDecision::Closed => {
                                    let _ = window_shutdown_tx.send(WindowLifecycleEvent::Closed);
                                }
                                WindowExitDecision::Delegated => {
                                    let _ = window_shutdown_tx
                                        .send(WindowLifecycleEvent::DelegatedOrFallback);
                                }
                                WindowExitDecision::FallbackBrowser => {
                                    eprintln!(
                                        "ATLAS desktop window exited prematurely; falling back to default browser..."
                                    );
                                    match open_url_in_browser(&fallback_url) {
                                        Ok(()) => {
                                            let _ = window_shutdown_tx
                                                .send(WindowLifecycleEvent::DelegatedOrFallback);
                                        }
                                        Err(fb_err) => {
                                            let _ = window_shutdown_tx
                                                .send(WindowLifecycleEvent::LaunchFailed(fb_err));
                                        }
                                    }
                                }
                            }
                        })
                        .await;
                    }
                    Ok((_info, None)) => {
                        let _ = window_shutdown_tx.send(WindowLifecycleEvent::DelegatedOrFallback);
                    }
                    Err(launch_err) => {
                        eprintln!(
                            "Desktop window launch failed ({}); falling back to default browser...",
                            launch_err
                        );
                        match open_url_in_browser(&open_url) {
                            Ok(()) => {
                                let _ = window_shutdown_tx
                                    .send(WindowLifecycleEvent::DelegatedOrFallback);
                            }
                            Err(fb_err) => {
                                let msg = format!(
                                    "Could not open ATLAS window ({}) or default browser ({}).",
                                    launch_err, fb_err
                                );
                                let _ = window_shutdown_tx
                                    .send(WindowLifecycleEvent::LaunchFailed(msg));
                            }
                        }
                    }
                }
            } else {
                if let Err(err) = open_url_in_browser(&open_url) {
                    let _ = window_shutdown_tx.send(WindowLifecycleEvent::LaunchFailed(err));
                } else {
                    let _ = window_shutdown_tx.send(WindowLifecycleEvent::DelegatedOrFallback);
                }
            }
        });
    } else {
        drop(window_shutdown_tx);
    }

    let fallback_tray_url = url.clone();
    let fallback_tray_dir = data_dir.clone();
    let fallback_tray_state = Arc::clone(&state);

    let shutdown = async move {
        if tray_mode {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = &mut tray_shutdown_rx => {}
            }
        } else if monitor_desktop_window {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                res = &mut window_shutdown_rx => {
                    match res {
                        Ok(WindowLifecycleEvent::Closed) => {
                            println!("\nATLAS desktop window closed — shutting down cleanly...");
                        }
                        Ok(WindowLifecycleEvent::LaunchFailed(msg)) => {
                            eprintln!("\nATLAS launch error: {}", msg);
                            #[cfg(target_os = "windows")]
                            if !has_console_window() {
                                show_windows_error_dialog("ATLAS Launch Error", &msg);
                            }
                        }
                        Ok(WindowLifecycleEvent::DelegatedOrFallback) | Err(_) => {
                            // Existing browser adopted the window (<1s) or default-browser fallback was used.
                            // When running console-less (e.g. via atlas-gui.exe), attach a minimal system
                            // tray icon so the user always has a visible Quit / Open control instead of an
                            // unreachable background server.
                            #[cfg(target_os = "windows")]
                            if !has_console_window() {
                                let (fb_quit_tx, fb_quit_rx) = tokio::sync::oneshot::channel::<()>();
                                if spawn_atlas_tray_with_actions(
                                    "ATLAS — Storage Guardian (Click to Open or Quit)",
                                    fallback_tray_url,
                                    fallback_tray_dir,
                                    fallback_tray_state,
                                    desktop_mode,
                                    prefer_gpui,
                                    fb_quit_tx,
                                )
                                .is_ok()
                                {
                                    tokio::select! {
                                        _ = tokio::signal::ctrl_c() => {}
                                        _ = fb_quit_rx => {}
                                    }
                                    println!("\nShutting down ATLAS cleanly...");
                                    return;
                                }
                            }
                            #[cfg(not(target_os = "windows"))]
                            let _ = (&fallback_tray_url, &fallback_tray_dir, &fallback_tray_state);
                            println!("\nATLAS window delegated to browser — press Ctrl+C to stop server.");
                            let _ = tokio::signal::ctrl_c().await;
                        }
                    }
                }
            }
        } else {
            let _ = (&fallback_tray_url, &fallback_tray_dir, &fallback_tray_state);
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                res = &mut window_shutdown_rx => {
                    if let Ok(WindowLifecycleEvent::LaunchFailed(msg)) = res {
                        eprintln!("\nATLAS launch error: {}", msg);
                        #[cfg(target_os = "windows")]
                        if !has_console_window() {
                            show_windows_error_dialog("ATLAS Launch Error", &msg);
                        }
                    } else {
                        let _ = tokio::signal::ctrl_c().await;
                    }
                }
            }
        }
        println!("\nShutting down ATLAS cleanly...");
    };

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        report_fatal_startup_error("ATLAS Server Error", &format!("ATLAS server error: {}", e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_handles_even_and_rejects_odd_lengths() {
        let raw = vec![0x00, 0x0a, 0xfe, 0xff];
        let hex = bytes_to_hex(&raw);
        assert_eq!(hex, "000afeff");
        assert_eq!(hex_to_bytes(&hex), Some(raw));
        assert_eq!(hex_to_bytes("abc"), None);
        assert_eq!(hex_to_bytes("zz"), None);
    }

    #[test]
    fn append_query_param_preserves_existing_query_and_hash() {
        assert_eq!(
            append_query_param("http://127.0.0.1:8742", "auth_hint", "elevated"),
            "http://127.0.0.1:8742/?auth_hint=elevated"
        );
        assert_eq!(
            append_query_param(
                "http://127.0.0.1:8742/?focus=C%3A%5CWork#storage",
                "auth_hint",
                "elevated"
            ),
            "http://127.0.0.1:8742/?focus=C%3A%5CWork&auth_hint=elevated#storage"
        );
    }

    #[test]
    fn parse_adb_scan_arg_supports_both_space_and_equals_forms() {
        let space = vec![
            "atlas".to_string(),
            "--adb-scan".to_string(),
            "R58M123456A".to_string(),
        ];
        assert_eq!(
            parse_adb_scan_arg(&space),
            Some(Ok("R58M123456A".to_string()))
        );

        let equals = vec!["atlas".to_string(), "--adb-scan=R58M123456A".to_string()];
        assert_eq!(
            parse_adb_scan_arg(&equals),
            Some(Ok("R58M123456A".to_string()))
        );

        let missing = vec!["atlas".to_string(), "--adb-scan".to_string()];
        assert!(matches!(parse_adb_scan_arg(&missing), Some(Err(_))));

        let empty_eq = vec!["atlas".to_string(), "--adb-scan=".to_string()];
        assert!(matches!(parse_adb_scan_arg(&empty_eq), Some(Err(_))));

        let unrelated = vec!["atlas".to_string(), "--no-browser".to_string()];
        assert_eq!(parse_adb_scan_arg(&unrelated), None);
    }

    #[test]
    fn parse_explicit_port_distinguishes_default_vs_explicit() {
        assert_eq!(parse_explicit_port(&["atlas".to_string()], None), None);
        assert_eq!(
            parse_explicit_port(
                &[
                    "atlas".to_string(),
                    "--port".to_string(),
                    "8799".to_string()
                ],
                None
            ),
            Some(8799)
        );
        assert_eq!(
            parse_explicit_port(&["atlas".to_string(), "--port=8800".to_string()], None),
            Some(8800)
        );
        assert_eq!(
            parse_explicit_port(&["atlas".to_string()], Some("8801")),
            Some(8801)
        );
    }

    #[test]
    fn classify_window_exit_handles_slow_edge_startup_boost_delegation() {
        // 1.2s–2.5s Edge delegation exit 0 -> Delegated (NOT Closed!)
        assert_eq!(
            classify_window_exit(Duration::from_millis(1800), true, true, false),
            WindowExitDecision::Delegated
        );
        // 2.2s failure before nonce consumed -> FallbackBrowser
        assert_eq!(
            classify_window_exit(Duration::from_millis(2200), false, true, false),
            WindowExitDecision::FallbackBrowser
        );
        // 4.5s exit 0 while nonce still pending (slow HDD delegation) -> Delegated
        assert_eq!(
            classify_window_exit(Duration::from_millis(4500), true, true, false),
            WindowExitDecision::Delegated
        );
        // 4.5s exit 0 AFTER nonce was consumed -> user closed the window -> Closed
        assert_eq!(
            classify_window_exit(Duration::from_millis(4500), true, false, false),
            WindowExitDecision::Closed
        );
        // GPUI window closed after 4.5s -> Closed
        assert_eq!(
            classify_window_exit(Duration::from_millis(4500), true, true, true),
            WindowExitDecision::Closed
        );
    }
}
