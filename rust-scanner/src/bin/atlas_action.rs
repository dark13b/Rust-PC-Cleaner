use atlas_scanner::action::build_section_plan;
use atlas_scanner::paths::resolve_legacy_cli_data_dir;
use std::env;

fn main() {
    let _ = atlas_scanner::platform::harden_windows_process();

    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: atlas_action plan <section> <prompt>");
        std::process::exit(1);
    }
    match args[1].as_str() {
        "plan" => {
            let data_dir = resolve_legacy_cli_data_dir();
            let section = &args[2];
            let prompt = args.get(3).map(|s| s.as_str()).unwrap_or("");
            let res = build_section_plan(&data_dir, section, prompt);
            println!("{}", serde_json::to_string(&res).unwrap_or_default());
        }
        "execute" => {
            eprintln!("Legacy JSON execution is disabled. Review an ATLAS plan before confirming with the main atlas CLI.");
            std::process::exit(1);
        }
        _ => {
            eprintln!("Unknown command");
            std::process::exit(1);
        }
    }
}
