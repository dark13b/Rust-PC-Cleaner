use atlas_scanner::collectors::collect_system_bootstrap;
use atlas_scanner::paths::{
    ensure_writable_data_dir, is_portable_mode, resolve_data_dir_path, set_portable_mode,
};
use atlas_scanner::server::{build_router, spawn_usn_delta_producer, AppState};
use std::env;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream as StdTcpStream};
use std::process::Command;
use std::time::Duration;
use tokio::net::TcpListener;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8742;

fn open_url_in_browser(url: &str) {
    let _ = Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
}

/// Probe `http://127.0.0.1:<port>/api/health` with a 500ms timeout to detect an existing ATLAS instance.
async fn is_atlas_already_running(port: u16) -> bool {
    tokio::task::spawn_blocking(move || {
        let addr: SocketAddr = format!("{}:{}", DEFAULT_HOST, port).parse().ok()?;
        let timeout = Duration::from_millis(500);
        let mut stream = StdTcpStream::connect_timeout(&addr, timeout).ok()?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let req = format!(
            "GET /api/health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            addr
        );
        stream.write_all(req.as_bytes()).ok()?;
        let mut buf = [0u8; 1024];
        let n = stream.read(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf[..n]);
        Some(
            text.contains("200 OK")
                && (text.contains("\"status\":\"ok\"") || text.contains("\"status\": \"ok\"")),
        )
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(false)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().collect();
    let cli_args = if args.len() > 1 { &args[1..] } else { &[] };
    if atlas_scanner::cli::is_cli_invocation(cli_args) {
        let code = atlas_scanner::cli::run_cli_from_args(cli_args);
        std::process::exit(code);
    }
    if let Some(pos) = args.iter().position(|a| a == "--bench") {
        let target = args.get(pos + 1).map(String::as_str).unwrap_or("C:\\");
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
    if let Some(pos) = args.iter().position(|a| a == "--adb-scan") {
        let Some(serial) = args.get(pos + 1) else {
            eprintln!("Usage: atlas --adb-scan <device-serial>");
            std::process::exit(2);
        };
        match atlas_scanner::adb::scan_android_storage(serial) {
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

    let no_browser = args.iter().any(|a| a == "--no-browser");
    let portable = args.iter().any(|a| a == "--portable") || is_portable_mode();
    if portable {
        set_portable_mode(true);
    }
    let tray_mode = args.iter().any(|a| a == "--tray");
    let prefer_gpui = args.iter().any(|a| a == "--gpui");
    let desktop_mode = !args.iter().any(|a| a == "--browser");
    let focus_path: Option<String> = args
        .windows(2)
        .find(|w| w[0] == "--focus-path")
        .map(|w| w[1].clone());

    let requested_port: u16 = args
        .windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse::<u16>().ok())
        .or_else(|| {
            env::var("ATLAS_PORT")
                .ok()
                .and_then(|v| v.trim().parse::<u16>().ok())
        })
        .unwrap_or(DEFAULT_PORT);

    // Bind localhost only: try requested port, detect existing ATLAS, or auto-pick 8743..=8752
    let listener = match TcpListener::bind((DEFAULT_HOST, requested_port)).await {
        Ok(l) => l,
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            if is_atlas_already_running(requested_port).await {
                let base_url = format!("http://{}:{}", DEFAULT_HOST, requested_port);
                let existing_url = match focus_path.as_deref() {
                    Some(fp) => atlas_scanner::platform::context_menu::build_focus_dashboard_url(
                        &base_url, fp,
                    ),
                    None => base_url,
                };
                println!(
                    "ATLAS is already running at {} — focusing window...",
                    existing_url
                );
                if !no_browser {
                    if desktop_mode {
                        let dd = resolve_data_dir_path(portable);
                        let _ = atlas_scanner::platform::desktop::launch_desktop_window(
                            &existing_url,
                            &dd,
                            prefer_gpui,
                            focus_path.as_deref(),
                        );
                    } else {
                        open_url_in_browser(&existing_url);
                    }
                }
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
                None => TcpListener::bind((DEFAULT_HOST, 0))
                    .await
                    .expect("Failed to bind any localhost port"),
            }
        }
        Err(e) => {
            eprintln!("Failed to bind {}:{}: {}", DEFAULT_HOST, requested_port, e);
            std::process::exit(1);
        }
    };

    let actual_port = listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(requested_port);
    let url = format!("http://{}:{}", DEFAULT_HOST, actual_port);

    let data_dir = resolve_data_dir_path(portable);
    if let Err(e) = ensure_writable_data_dir(&data_dir) {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }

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
    println!("  Data Dir      : {}", data_dir.display());
    println!("  Binding       : Localhost-only (127.0.0.1)");
    println!("  Quit          : Press Ctrl+C");
    println!("================================================================");

    let launch_url = match focus_path.as_deref() {
        Some(fp) => atlas_scanner::platform::context_menu::build_focus_dashboard_url(&url, fp),
        None => url.clone(),
    };

    let state = AppState::new(DEFAULT_HOST.to_string(), actual_port, data_dir.clone());
    let _usn_producer = spawn_usn_delta_producer(std::sync::Arc::clone(&state));
    let app = build_router(state);

    let (tray_shutdown_tx, mut tray_shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    if tray_mode {
        println!("  Tray Mode     : Active (opt-in read-only growth monitor)");
        let tray_url = url.clone();
        let tray_data_dir = data_dir.clone();

        // Scheduled read-only snapshot growth alert task (never deletes anything)
        let sched_url = url.clone();
        let sched_dir = data_dir.clone();
        tokio::spawn(async move {
            loop {
                let settings = atlas_scanner::settings::load_settings(&sched_dir);
                let interval_secs = (settings.tray_alert_interval_hours as u64).max(1) * 3600;
                tokio::time::sleep(Duration::from_secs(interval_secs)).await;
                if settings.tray_alerts_enabled {
                    let report = atlas_scanner::platform::tray::evaluate_growth_alert(
                        &sched_dir,
                        settings.tray_alert_threshold_gb as f64,
                        &sched_url,
                    );
                    if report.triggered {
                        let _ = atlas_scanner::platform::tray::send_growth_toast(&report);
                    }
                }
            }
        });

        #[cfg(target_os = "windows")]
        {
            let quit_tx = std::sync::Mutex::new(Some(tray_shutdown_tx));
            let _ = atlas_scanner::platform::tray::spawn_windows_tray(
                "ATLAS — Storage Guardian",
                move |action| match action {
                    atlas_scanner::platform::tray::TrayAction::OpenDashboard => {
                        if desktop_mode {
                            let _ = atlas_scanner::platform::desktop::launch_desktop_window(
                                &tray_url,
                                &tray_data_dir,
                                prefer_gpui,
                                None,
                            );
                        } else {
                            open_url_in_browser(&tray_url);
                        }
                    }
                    atlas_scanner::platform::tray::TrayAction::QuickScan => {
                        let dd = tray_data_dir.clone();
                        std::thread::spawn(move || {
                            let _ = atlas_scanner::scanner::run_storage_scan(&dd, |_| {});
                        });
                    }
                    atlas_scanner::platform::tray::TrayAction::CheckGrowthNow => {
                        let settings = atlas_scanner::settings::load_settings(&tray_data_dir);
                        let report = atlas_scanner::platform::tray::evaluate_growth_alert(
                            &tray_data_dir,
                            settings.tray_alert_threshold_gb as f64,
                            &tray_url,
                        );
                        let _ = atlas_scanner::platform::tray::send_growth_toast(&report);
                    }
                    atlas_scanner::platform::tray::TrayAction::Quit => {
                        if let Ok(mut guard) = quit_tx.lock() {
                            if let Some(tx) = guard.take() {
                                let _ = tx.send(());
                            }
                        }
                    }
                },
            );
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (tray_shutdown_tx, tray_url, tray_data_dir);
        }
    } else {
        drop(tray_shutdown_tx);
    }

    let (window_shutdown_tx, mut window_shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let monitor_desktop_window = !no_browser && !tray_mode && desktop_mode;

    if !no_browser && !tray_mode {
        let open_url = launch_url;
        let dd = data_dir.clone();
        let fp = focus_path.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if desktop_mode {
                match atlas_scanner::platform::desktop::launch_desktop_window_with_child(
                    &open_url,
                    &dd,
                    prefer_gpui,
                    fp.as_deref(),
                ) {
                    Ok((_info, Some(mut child))) => {
                        let launched_at = std::time::Instant::now();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = child.wait();
                            if launched_at.elapsed() >= Duration::from_secs(1) {
                                let _ = window_shutdown_tx.send(());
                            }
                        })
                        .await;
                    }
                    _ => {
                        drop(window_shutdown_tx);
                    }
                }
            } else {
                drop(window_shutdown_tx);
                open_url_in_browser(&open_url);
            }
        });
    } else {
        drop(window_shutdown_tx);
    }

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
                    if res.is_ok() {
                        println!("\nATLAS desktop window closed — shutting down cleanly...");
                    } else {
                        // Spawned launcher delegated to an existing browser process (<1s) or fell back;
                        // keep serving until Ctrl+C.
                        let _ = tokio::signal::ctrl_c().await;
                    }
                }
            }
        } else {
            let _ = tokio::signal::ctrl_c().await;
        }
        println!("\nShutting down ATLAS cleanly...");
    };

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        eprintln!("ATLAS server error: {}", e);
        std::process::exit(1);
    }
}
