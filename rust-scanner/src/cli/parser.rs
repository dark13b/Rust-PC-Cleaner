use super::EXIT_USAGE;
use std::path::PathBuf;

// ============================================================================
// CLI Command Parsing
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub enum CliCommand {
    Scan {
        category: String,
        simple: bool,
    },
    Plan {
        section: String,
        filter: String,
        min_age_days: Option<u64>,
        export_ps1: Option<PathBuf>,
    },
    Tui {
        path: Option<PathBuf>,
    },
    CheckLocks {
        path: PathBuf,
    },
    Clean {
        plan_id: String,
        item_ids: Vec<String>,
        apply: bool,
        dry_run_explicit: bool,
    },
    CleanersScan {
        category: Option<String>,
        min_age_days: Option<u64>,
    },
    CleanersPlan {
        category: Option<String>,
        min_age_days: Option<u64>,
    },
    Completions {
        shell: String,
    },
    History {
        limit: Option<usize>,
    },
    JournalVerify,
    JournalRepair,
    Restore {
        last: bool,
        session_id: Option<String>,
    },
    Status,
    Selftest,
    Mcp,
    RulesVerify {
        file: PathBuf,
    },
    RulesValidate {
        file: PathBuf,
    },
    RulesTest {
        file: PathBuf,
        dir: PathBuf,
    },
    VerifyBackup {
        src: PathBuf,
        dst: PathBuf,
    },
    Diff {
        dir_a: PathBuf,
        dir_b: PathBuf,
    },
    Bench {
        target: String,
    },
    Digest {
        format: String,
        output: Option<PathBuf>,
        toast: bool,
    },
    Audit {
        format: String,
        redact_paths: bool,
        output: Option<PathBuf>,
    },
    Help,
    Version,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCli {
    pub command: CliCommand,
    pub json: bool,
    pub portable: bool,
    pub data_dir_override: Option<PathBuf>,
}

/// Returns `true` if `args` (excluding `argv[0]`) should be dispatched to the CLI parser:
/// - Empty args or pure server/hook invocations (`--port`, `--no-browser`, `--portable`,
///   `--data-dir`, `--tray`, `--browser`, `--gpui`, `--focus-path`, `--bench`,
///   `--register-context-menu`, `--unregister-context-menu`, `--adb-devices`, `--adb-scan`)
///   return `false`.
/// - Known CLI subcommands, help/version flags, `--json`, AND unknown flags/typos
///   (`atlas scna`, `atlas --foo`) return `true` so unknown invocations fail with exit code 2
///   instead of silently launching the GUI server (#6 item 12).
pub fn is_cli_invocation(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--no-browser"
            | "--portable"
            | "--tray"
            | "--browser"
            | "--gpui"
            | "--register-context-menu"
            | "--unregister-context-menu"
            | "--adb-devices" => {
                i += 1;
            }
            "--port" | "--data-dir" | "--focus-path" | "--adb-scan" => {
                if i + 1 >= args.len() {
                    return true;
                }
                i += 2;
            }
            "--bench" => {
                // `--bench` accepts an optional drive target (e.g. `atlas --bench C:\`)
                if i + 1 < args.len() && !args[i + 1].starts_with('-') {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            s if s.starts_with("--port=")
                || s.starts_with("--data-dir=")
                || s.starts_with("--focus-path=")
                || s.starts_with("--adb-scan=") =>
            {
                i += 1;
            }
            // Any CLI subcommand, `--json`, `-h`/`--help`, `-V`/`--version`, or unknown flag/typo
            _ => return true,
        }
    }
    false
}

pub fn parse_cli_args(args: &[String]) -> Result<ParsedCli, (i32, &'static str, String, bool)> {
    let json_flag = args.iter().any(|a| a == "--json");
    let mut portable = false;
    let mut data_dir_override: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::with_capacity(args.len());

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                i += 1;
            }
            "--portable" => {
                portable = true;
                i += 1;
            }
            "--data-dir" => {
                let Some(val) = args.get(i + 1) else {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        "Flag --data-dir requires a path value".to_string(),
                        json_flag,
                    ));
                };
                let trimmed = val.trim();
                if trimmed.is_empty() || trimmed.starts_with('-') {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        format!("Invalid path value for --data-dir: '{}'", val),
                        json_flag,
                    ));
                }
                data_dir_override = Some(PathBuf::from(trimmed));
                i += 2;
            }
            other if other.starts_with("--data-dir=") => {
                let val = &other["--data-dir=".len()..];
                let trimmed = val.trim();
                if trimmed.is_empty() || trimmed.starts_with('-') {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        format!("Invalid path value for --data-dir: '{}'", val),
                        json_flag,
                    ));
                }
                data_dir_override = Some(PathBuf::from(trimmed));
                i += 1;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }

    let Some(subcmd) = rest.first().map(String::as_str) else {
        return Ok(ParsedCli {
            command: CliCommand::Help,
            json: json_flag,
            portable,
            data_dir_override,
        });
    };

    let sub_args = &rest[1..];
    let command = match subcmd {
        "help" | "-h" | "--help" => CliCommand::Help,
        "-V" | "--version" => CliCommand::Version,
        "status" => {
            if !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!("Unexpected argument '{}' for `atlas status`", sub_args[0]),
                    json_flag,
                ));
            }
            CliCommand::Status
        }
        "selftest" => {
            if !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!("Unexpected argument '{}' for `atlas selftest`", sub_args[0]),
                    json_flag,
                ));
            }
            CliCommand::Selftest
        }
        "mcp" => {
            if !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!("Unexpected argument '{}' for `atlas mcp`", sub_args[0]),
                    json_flag,
                ));
            }
            CliCommand::Mcp
        }
        "scan" => {
            let mut category = "storage".to_string();
            let mut simple = false;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--simple" => {
                        simple = true;
                        j += 1;
                    }
                    "--category" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --category requires a value (storage|system|git|software|classify|all)".to_string(),
                                json_flag,
                            ));
                        };
                        category = val.to_lowercase();
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas scan`", other),
                            json_flag,
                        ));
                    }
                }
            }
            if !matches!(
                category.as_str(),
                "storage" | "system" | "git" | "software" | "classify" | "all"
            ) {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!(
                        "Unknown scan category '{}'. Expected: storage, system, git, software, classify, all",
                        category
                    ),
                    json_flag,
                ));
            }
            CliCommand::Scan { category, simple }
        }
        "plan" => {
            let mut min_age_days: Option<u64> = None;
            let mut export_ps1: Option<PathBuf> = None;
            let mut positional: Vec<String> = Vec::new();
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--min-age" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --min-age requires a non-negative integer number of days"
                                    .to_string(),
                                json_flag,
                            ));
                        };
                        let days = val.parse::<u64>().map_err(|_| {
                            (
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                format!("Invalid --min-age value '{}'", val),
                                json_flag,
                            )
                        })?;
                        min_age_days = Some(days);
                        j += 2;
                    }
                    "--export-ps1" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --export-ps1 requires an output .ps1 path".to_string(),
                                json_flag,
                            ));
                        };
                        export_ps1 = Some(PathBuf::from(val));
                        j += 2;
                    }
                    other => {
                        positional.push(other.to_string());
                        j += 1;
                    }
                }
            }
            if positional.len() < 2 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas plan <section> \"<filter>\" [--min-age <days>] [--export-ps1 <path>] [--json]"
                        .to_string(),
                    json_flag,
                ));
            }
            let section = positional[0].trim().to_lowercase();
            let filter = positional[1..].join(" ");
            if section.is_empty() || filter.trim().is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Both <section> and \"<filter>\" must be non-empty".to_string(),
                    json_flag,
                ));
            }
            CliCommand::Plan {
                section,
                filter,
                min_age_days,
                export_ps1,
            }
        }
        "tui" => {
            if sub_args.len() > 1 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas tui [PATH]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::Tui {
                path: sub_args.first().map(PathBuf::from),
            }
        }
        "--check-locks" => {
            if sub_args.len() != 1 || sub_args[0].trim().is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas --check-locks <PATH> [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::CheckLocks {
                path: PathBuf::from(sub_args[0].trim()),
            }
        }
        s if s.starts_with("--check-locks=") => {
            let val = s["--check-locks=".len()..].trim();
            if val.is_empty() || !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas --check-locks=<PATH> [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::CheckLocks {
                path: PathBuf::from(val),
            }
        }
        "cleaners" => {
            let Some(action) = sub_args.first().map(|s| s.to_lowercase()) else {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas cleaners <scan|plan> [--category <cat>] [--min-age <days>] [--json]".to_string(),
                    json_flag,
                ));
            };
            let mut category: Option<String> = None;
            let mut min_age_days: Option<u64> = None;
            let mut j = 1usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--category" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --category requires a cleaner category name".to_string(),
                                json_flag,
                            ));
                        };
                        category = Some(val.trim().to_lowercase());
                        j += 2;
                    }
                    "--min-age" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --min-age requires a non-negative integer number of days"
                                    .to_string(),
                                json_flag,
                            ));
                        };
                        let days = val.parse::<u64>().map_err(|_| {
                            (
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                format!("Invalid --min-age value '{}'", val),
                                json_flag,
                            )
                        })?;
                        min_age_days = Some(days);
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas cleaners`", other),
                            json_flag,
                        ));
                    }
                }
            }
            match action.as_str() {
                "scan" => CliCommand::CleanersScan {
                    category,
                    min_age_days,
                },
                "plan" => CliCommand::CleanersPlan {
                    category,
                    min_age_days,
                },
                other => {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        format!(
                            "Unknown cleaners subcommand '{}'. Expected: scan, plan",
                            other
                        ),
                        json_flag,
                    ));
                }
            }
        }
        "completions" => {
            if sub_args.len() != 1 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas completions <powershell|bash|zsh|fish>".to_string(),
                    json_flag,
                ));
            }
            let shell = sub_args[0].trim().to_lowercase();
            if !matches!(shell.as_str(), "powershell" | "bash" | "zsh" | "fish") {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!(
                        "Unsupported shell '{}'. Expected: powershell, bash, zsh, fish",
                        shell
                    ),
                    json_flag,
                ));
            }
            CliCommand::Completions { shell }
        }
        "clean" => {
            let mut plan_id: Option<String> = None;
            let mut item_ids: Vec<String> = Vec::new();
            let mut apply = false;
            let mut dry_run_explicit = false;

            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--plan" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --plan requires a plan ID".to_string(),
                                json_flag,
                            ));
                        };
                        plan_id = Some(val.trim().to_string());
                        j += 2;
                    }
                    "--items" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --items requires one or more comma-separated item IDs"
                                    .to_string(),
                                json_flag,
                            ));
                        };
                        for part in val.split(',') {
                            let id = part.trim();
                            if !id.is_empty() {
                                item_ids.push(id.to_string());
                            }
                        }
                        j += 2;
                    }
                    "--dry-run" => {
                        dry_run_explicit = true;
                        j += 1;
                    }
                    "--apply" => {
                        apply = true;
                        j += 1;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas clean`", other),
                            json_flag,
                        ));
                    }
                }
            }

            if dry_run_explicit && apply {
                return Err((
                    EXIT_USAGE,
                    "CONFLICTING_FLAGS",
                    "Cannot pass both --dry-run and --apply together".to_string(),
                    json_flag,
                ));
            }
            let Some(plan_id) = plan_id.filter(|s| !s.is_empty()) else {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas clean --plan <id> --items <ids> [--dry-run | --apply] [--json]"
                        .to_string(),
                    json_flag,
                ));
            };
            if item_ids.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Flag --items must specify at least one item ID".to_string(),
                    json_flag,
                ));
            }

            CliCommand::Clean {
                plan_id,
                item_ids,
                apply,
                dry_run_explicit,
            }
        }
        "history" => {
            let mut limit: Option<usize> = None;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--limit" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --limit requires a positive integer".to_string(),
                                json_flag,
                            ));
                        };
                        let parsed = val.parse::<usize>().map_err(|_| {
                            (
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                format!("Invalid --limit value '{}'", val),
                                json_flag,
                            )
                        })?;
                        limit = Some(parsed);
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas history`", other),
                            json_flag,
                        ));
                    }
                }
            }
            CliCommand::History { limit }
        }
        "restore" => {
            let mut last = false;
            let mut session_id: Option<String> = None;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--last" => {
                        last = true;
                        j += 1;
                    }
                    "--session" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --session requires a session ID".to_string(),
                                json_flag,
                            ));
                        };
                        session_id = Some(val.trim().to_string());
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas restore`", other),
                            json_flag,
                        ));
                    }
                }
            }
            if last && session_id.is_some() {
                return Err((
                    EXIT_USAGE,
                    "CONFLICTING_FLAGS",
                    "Specify either --last or --session <id>, not both".to_string(),
                    json_flag,
                ));
            }
            if !last && session_id.as_deref().unwrap_or("").is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas restore (--last | --session <id>) [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::Restore { last, session_id }
        }
        "journal" => {
            let sub = sub_args.first().map(|s| s.as_str()).unwrap_or("");
            if sub_args.len() != 1 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas journal <verify|repair> [--json]".to_string(),
                    json_flag,
                ));
            }
            match sub {
                "verify" => CliCommand::JournalVerify,
                "repair" => CliCommand::JournalRepair,
                _ => {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        "Usage: atlas journal <verify|repair> [--json]".to_string(),
                        json_flag,
                    ));
                }
            }
        }
        "rules" => {
            let sub = sub_args.first().map(|s| s.as_str()).unwrap_or("");
            match sub {
                "verify" => {
                    if sub_args.len() < 2 {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            "Usage: atlas rules verify <file.toml> [--json]".to_string(),
                            json_flag,
                        ));
                    }
                    CliCommand::RulesVerify {
                        file: PathBuf::from(&sub_args[1]),
                    }
                }
                "validate" => {
                    if sub_args.len() != 2 {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            "Usage: atlas rules validate <file.toml> [--json]".to_string(),
                            json_flag,
                        ));
                    }
                    CliCommand::RulesValidate {
                        file: PathBuf::from(&sub_args[1]),
                    }
                }
                "test" => {
                    if sub_args.len() < 2 {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            "Usage: atlas rules test <file.toml> --dir <fixture> [--json]"
                                .to_string(),
                            json_flag,
                        ));
                    }
                    let file = PathBuf::from(&sub_args[1]);
                    let mut dir: Option<PathBuf> = None;
                    let mut j = 2usize;
                    while j < sub_args.len() {
                        match sub_args[j].as_str() {
                            "--dir" => {
                                let Some(val) = sub_args.get(j + 1) else {
                                    return Err((
                                        EXIT_USAGE,
                                        "INVALID_ARGS",
                                        "Flag --dir requires a fixture directory path".to_string(),
                                        json_flag,
                                    ));
                                };
                                dir = Some(PathBuf::from(val));
                                j += 2;
                            }
                            other if other.starts_with("--dir=") => {
                                let val = &other["--dir=".len()..];
                                if val.trim().is_empty() {
                                    return Err((
                                        EXIT_USAGE,
                                        "INVALID_ARGS",
                                        "Flag --dir= requires a non-empty directory path"
                                            .to_string(),
                                        json_flag,
                                    ));
                                }
                                dir = Some(PathBuf::from(val.trim()));
                                j += 1;
                            }
                            other => {
                                return Err((
                                    EXIT_USAGE,
                                    "INVALID_ARGS",
                                    format!(
                                        "Unexpected argument '{}' for `atlas rules test`",
                                        other
                                    ),
                                    json_flag,
                                ));
                            }
                        }
                    }
                    let Some(dir) = dir else {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            "Usage: atlas rules test <file.toml> --dir <fixture> [--json]"
                                .to_string(),
                            json_flag,
                        ));
                    };
                    CliCommand::RulesTest { file, dir }
                }
                _ => {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        "Usage: atlas rules <verify|validate|test> <file.toml> [--dir <fixture>] [--json]"
                            .to_string(),
                        json_flag,
                    ));
                }
            }
        }
        "verify-backup" => {
            if sub_args.len() != 2 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas verify-backup <src> <dst> [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::VerifyBackup {
                src: PathBuf::from(&sub_args[0]),
                dst: PathBuf::from(&sub_args[1]),
            }
        }
        "diff" => {
            if sub_args.len() != 2 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas diff <dirA> <dirB> [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::Diff {
                dir_a: PathBuf::from(&sub_args[0]),
                dir_b: PathBuf::from(&sub_args[1]),
            }
        }
        "--bench" => {
            if sub_args.len() > 1 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas --bench [DRIVE] [--json]".to_string(),
                    json_flag,
                ));
            }
            let target = sub_args
                .first()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "C:\\".to_string());
            CliCommand::Bench { target }
        }
        "digest" => {
            let mut format = if json_flag { "json" } else { "md" }.to_string();
            let mut output: Option<PathBuf> = None;
            let mut toast = false;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--format" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --format requires md, json, or html".to_string(),
                                json_flag,
                            ));
                        };
                        format = val.trim().to_lowercase();
                        j += 2;
                    }
                    "--output" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --output requires a file path".to_string(),
                                json_flag,
                            ));
                        };
                        output = Some(PathBuf::from(val));
                        j += 2;
                    }
                    "--toast" => {
                        toast = true;
                        j += 1;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas digest`", other),
                            json_flag,
                        ));
                    }
                }
            }
            if !matches!(format.as_str(), "md" | "json" | "html") {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!(
                        "Unsupported digest format '{}'. Expected: md, json, html",
                        format
                    ),
                    json_flag,
                ));
            }
            CliCommand::Digest {
                format,
                output,
                toast,
            }
        }
        "audit" => {
            let mut format = if json_flag { "json" } else { "sarif" }.to_string();
            let mut redact_paths = false;
            let mut output: Option<PathBuf> = None;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--format" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --format requires sarif, html, or json".to_string(),
                                json_flag,
                            ));
                        };
                        format = val.trim().to_lowercase();
                        j += 2;
                    }
                    "--redact-paths" => {
                        redact_paths = true;
                        j += 1;
                    }
                    "--output" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --output requires a file path".to_string(),
                                json_flag,
                            ));
                        };
                        output = Some(PathBuf::from(val));
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas audit`", other),
                            json_flag,
                        ));
                    }
                }
            }
            if !matches!(format.as_str(), "sarif" | "html" | "json") {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!(
                        "Unsupported audit format '{}'. Expected: sarif, html, json",
                        format
                    ),
                    json_flag,
                ));
            }
            CliCommand::Audit {
                format,
                redact_paths,
                output,
            }
        }
        other => {
            return Err((
                EXIT_USAGE,
                "UNKNOWN_COMMAND",
                format!(
                    "Unknown subcommand '{}'. Run `atlas --help` for usage.",
                    other
                ),
                json_flag,
            ));
        }
    };

    Ok(ParsedCli {
        command,
        json: json_flag,
        portable,
        data_dir_override,
    })
}

pub fn usage_text() -> String {
    format!(
        "ATLAS v{} — Local-first Windows PC Auditor & Safe Cleaner\n\
\n\
SERVER & DESKTOP MODE (default when no subcommand is given):\n\
  atlas [--port <PORT>] [--no-browser] [--browser] [--gpui] [--tray] [--portable]\n\
        [--data-dir <PATH> | --data-dir=<PATH>] [--focus-path <PATH>]\n\
  atlas --bench [DRIVE] [--json]\n\
  atlas --register-context-menu | --unregister-context-menu\n\
  atlas --adb-devices | --adb-scan <SERIAL>\n\
\n\
CLI SUBCOMMANDS:\n\
  atlas scan [--category <storage|system|git|software|classify|all>] [--simple] [--json]\n\
  atlas plan <section> \"<filter>\" [--min-age <days>] [--export-ps1 <path>] [--json]\n\
  atlas tui [PATH]\n\
  atlas clean --plan <id> --items <id1,id2> [--dry-run | --apply] [--json]\n\
      (Dry-run is the default; --apply is required to move items to Recycle Bin)\n\
  atlas cleaners <scan|plan> [--category <cat>] [--min-age <days>] [--json]\n\
  atlas rules verify <file.toml> [--json]\n\
  atlas rules validate <file.toml> [--json]\n\
  atlas rules test <file.toml> --dir <fixture> [--json]\n\
  atlas verify-backup <src> <dst> [--json]\n\
  atlas diff <dirA> <dirB> [--json]\n\
  atlas digest [--format md|json|html] [--output <path>] [--toast] [--json]\n\
  atlas audit [--format sarif|html|json] [--redact-paths] [--output <path>] [--json]\n\
  atlas completions <powershell|bash|zsh|fish>\n\
  atlas history [--limit <N>] [--json]\n\
  atlas journal <verify|repair> [--json]\n\
  atlas restore (--last | --session <id>) [--json]\n\
  atlas status [--json]\n\
  atlas selftest [--json]\n\
  atlas mcp\n\
      (Read-only JSON-RPC 2.0 MCP server over stdio; never deletes files)\n\
\n\
GLOBAL FLAGS:\n\
  --json             Emit structured JSON envelope {{ok, data, error}}\n\
  --portable         Use <exe_dir>/atlas-data\n\
  --data-dir <PATH>  Override ATLAS data directory (also supports --data-dir=<PATH>)\n\
\n\
EXIT CODES:\n\
  0  Success\n\
  1  Runtime / execution error\n\
  2  Invalid arguments / usage error\n\
  3  Not found or expired (plan, session, dataset)\n\
  4  Blocked by safety policy or forged item ID\n\
  5  Partial execution failure",
        env!("CARGO_PKG_VERSION")
    )
}
