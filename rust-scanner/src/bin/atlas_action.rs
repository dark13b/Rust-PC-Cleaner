use atlas_scanner::action::{build_section_plan, execute_plan_items, PlannedItem};
use atlas_scanner::paths::resolve_legacy_cli_data_dir;
use std::env;
use std::fs;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!(
            "Usage: atlas_action plan <section> <prompt> | atlas_action execute <json_file>"
        );
        std::process::exit(1);
    }
    let data_dir = resolve_legacy_cli_data_dir();
    match args[1].as_str() {
        "plan" => {
            let section = &args[2];
            let prompt = args.get(3).map(|s| s.as_str()).unwrap_or("");
            let res = build_section_plan(&data_dir, section, prompt);
            println!("{}", serde_json::to_string(&res).unwrap_or_default());
        }
        "execute" => {
            let json_path = &args[2];
            let raw = match fs::read_to_string(json_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("Failed to read execute payload: {}", e);
                    std::process::exit(1);
                }
            };
            let items: Vec<PlannedItem> = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("Failed to parse items: {}", e);
                    std::process::exit(1);
                }
            };
            let res = execute_plan_items(items);
            println!("{}", serde_json::to_string(&res).unwrap_or_default());
        }
        _ => {
            eprintln!("Unknown command");
            std::process::exit(1);
        }
    }
}
