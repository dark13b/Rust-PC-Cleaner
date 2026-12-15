use atlas_scanner::paths::resolve_legacy_cli_data_dir;
use atlas_scanner::scanner::run_storage_scan_with_summary;
use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CliOptions {
    json: bool,
    summary: bool,
    data_dir: Option<PathBuf>,
    help: bool,
}

fn usage_text() -> &'static str {
    concat!(
        "ATLAS Storage Scanner (atlas-scanner)\n\n",
        "USAGE:\n",
        "  atlas-scanner [OPTIONS]\n\n",
        "OPTIONS:\n",
        "  --json               Emit machine-readable JSON scan summary to stdout (logs go to stderr)\n",
        "  --summary            Emit a human-readable summary table to stdout\n",
        "  --data-dir <PATH>    Override output data directory (default: ATLAS data directory)\n",
        "  -h, --help           Show this help message and exit\n",
    )
}

fn parse_cli_args<I, S>(args: I) -> Result<CliOptions, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut opts = CliOptions::default();
    let mut iter = args.into_iter().skip(1);

    while let Some(arg) = iter.next() {
        let a = arg.as_ref();
        match a {
            "--json" => opts.json = true,
            "--summary" => opts.summary = true,
            "-h" | "--help" => opts.help = true,
            "--data-dir" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "Missing path value for --data-dir".to_string())?;
                let v = val.as_ref().trim();
                if v.is_empty() || v.starts_with('-') {
                    return Err(format!("Invalid path value for --data-dir: '{}'", v));
                }
                opts.data_dir = Some(PathBuf::from(v));
            }
            other if other.starts_with("--data-dir=") => {
                let v = other.trim_start_matches("--data-dir=").trim();
                if v.is_empty() {
                    return Err("Missing path value for --data-dir=".to_string());
                }
                opts.data_dir = Some(PathBuf::from(v));
            }
            unknown => {
                return Err(format!("Unknown option: {}", unknown));
            }
        }
    }

    Ok(opts)
}

fn main() {
    let opts = match parse_cli_args(env::args()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("Error: {}\n\n{}", e, usage_text());
            std::process::exit(2);
        }
    };

    if opts.help {
        print!("{}", usage_text());
        std::process::exit(0);
    }

    let data_dir = opts.data_dir.unwrap_or_else(resolve_legacy_cli_data_dir);
    let log_to_stderr = opts.json || opts.summary;

    let result = run_storage_scan_with_summary(&data_dir, |line| {
        if log_to_stderr {
            eprintln!("{}", line);
        } else {
            println!("{}", line);
        }
    });

    match result {
        Ok(summary) => {
            if opts.json {
                if opts.summary {
                    eprintln!("\n{}", summary.format_summary_table());
                }
                match summary.to_json_string() {
                    Ok(j) => println!("{}", j),
                    Err(e) => {
                        eprintln!("[RUST] JSON serialization error: {}", e);
                        std::process::exit(1);
                    }
                }
            } else if opts.summary {
                println!("{}", summary.format_summary_table());
            }
        }
        Err(e) => {
            eprintln!("[RUST] Scanner error: {}", e);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_no_flags() {
        let opts = parse_cli_args(["atlas-scanner"]).expect("default args");
        assert_eq!(opts, CliOptions::default());
    }

    #[test]
    fn parses_json_summary_and_data_dir_flags() {
        let opts = parse_cli_args([
            "atlas-scanner",
            "--json",
            "--summary",
            "--data-dir",
            r"D:\atlas-out",
        ])
        .expect("valid flags");
        assert!(opts.json);
        assert!(opts.summary);
        assert_eq!(opts.data_dir, Some(PathBuf::from(r"D:\atlas-out")));
        assert!(!opts.help);
    }

    #[test]
    fn parses_equals_data_dir_and_help_variants() {
        let opts = parse_cli_args(["atlas-scanner", "--data-dir=C:\\tmp\\atlas", "-h"])
            .expect("equals syntax");
        assert_eq!(opts.data_dir, Some(PathBuf::from(r"C:\tmp\atlas")));
        assert!(opts.help);

        let opts2 = parse_cli_args(["atlas-scanner", "--help"]).expect("--help");
        assert!(opts2.help);
    }

    #[test]
    fn rejects_unknown_flags_and_missing_data_dir_value() {
        assert!(parse_cli_args(["atlas-scanner", "--unknown"]).is_err());
        assert!(parse_cli_args(["atlas-scanner", "--data-dir"]).is_err());
        assert!(parse_cli_args(["atlas-scanner", "--data-dir="]).is_err());
        assert!(parse_cli_args(["atlas-scanner", "--data-dir", "--json"]).is_err());
    }

    #[test]
    fn usage_text_documents_all_flags() {
        let u = usage_text();
        assert!(u.contains("--json"));
        assert!(u.contains("--summary"));
        assert!(u.contains("--data-dir"));
        assert!(u.contains("--help"));
    }
}
