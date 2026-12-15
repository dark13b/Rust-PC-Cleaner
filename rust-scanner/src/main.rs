use atlas_scanner::paths::resolve_legacy_cli_data_dir;
use atlas_scanner::scanner::run_storage_scan;

fn main() {
    let data_dir = resolve_legacy_cli_data_dir();
    if let Err(e) = run_storage_scan(&data_dir, |line| println!("{}", line)) {
        eprintln!("[RUST] Scanner error: {}", e);
        std::process::exit(1);
    }
}
