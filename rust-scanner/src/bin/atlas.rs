use atlas_scanner::collectors::collect_system_bootstrap;
use atlas_scanner::paths::{
    ensure_writable_data_dir, is_portable_mode, resolve_data_dir_path, set_portable_mode,
};
use atlas_scanner::server::{build_router, spawn_usn_delta_producer, AppState};
use std::env;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream as StdTcpStream};
use std::time::Duration;
use tokio::net::TcpListener;

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8742;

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
    let no_browser = args.iter().any(|a| a == "--no-browser");
    let portable = args.iter().any(|a| a == "--portable") || is_portable_mode();
    if portable {
        set_portable_mode(true);
    }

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
                let existing_url = format!("http://{}:{}", DEFAULT_HOST, requested_port);
                println!(
                    "ATLAS is already running at {} — opening browser...",
                    existing_url
                );
                if !no_browser {
                    let _ = open::that(&existing_url);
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

    let state = AppState::new(DEFAULT_HOST.to_string(), actual_port, data_dir);
    let _usn_producer = spawn_usn_delta_producer(std::sync::Arc::clone(&state));
    let app = build_router(state);

    if !no_browser {
        let open_url = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let _ = open::that(&open_url);
        });
    }

    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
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
