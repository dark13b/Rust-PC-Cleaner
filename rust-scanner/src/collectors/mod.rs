mod classify;
mod git_dev;
pub mod package_audit;
mod software;
mod system;
mod tools;

#[cfg(test)]
mod tests;

pub use classify::collect_classify_and_plan;
pub use git_dev::{collect_git_and_dev, collect_git_and_dev_cancelable};
pub use software::collect_software_and_security;
pub use system::{collect_system_bootstrap, collect_system_full, query_nvidia_smi_live};
pub use tools::collect_tools_registry;

use std::os::windows::process::CommandExt;
use std::process::Command;
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn round_dp(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

fn run_cmd_quiet(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    let out = crate::project_guard::run_command_with_timeout(
        &mut cmd,
        std::time::Duration::from_secs(10),
    )?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn parse_opt_f64(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn parse_opt_u64(s: &str) -> Option<u64> {
    parse_opt_f64(s).map(|v| v.round().max(0.0) as u64)
}
