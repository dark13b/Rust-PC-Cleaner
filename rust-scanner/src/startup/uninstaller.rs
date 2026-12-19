use super::{UninstallHive, UninstallLaunchResult};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::platform::registry::{RegKey, KEY_READ};
use crate::platform::{expand_env_strings_win, resolve_system32_exe};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, TokenPrimary, TOKEN_ADJUST_DEFAULT,
    TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
// ============================================================================
// Uninstall launcher (visibly, NEVER silent, de-elevated for HKCU)
// ============================================================================

const BLOCKED_UNINSTALL_INTERPRETERS: &[&str] = &[
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
    "mshta",
    "mshta.exe",
    "wscript",
    "wscript.exe",
    "cscript",
    "cscript.exe",
    "regsvr32",
    "regsvr32.exe",
    "certutil",
    "certutil.exe",
    "bitsadmin",
    "bitsadmin.exe",
    "forfiles",
    "forfiles.exe",
    "pcalua",
    "pcalua.exe",
];

pub fn validate_uninstall_subkey(subkey: &str) -> Result<&str, String> {
    let s = subkey.trim();
    if s.is_empty()
        || s.contains('\\')
        || s.contains('/')
        || s.contains('\0')
        || s == "."
        || s == ".."
    {
        return Err("Invalid Uninstall registry subkey name".to_string());
    }
    Ok(s)
}

fn is_silent_uninstall_arg(arg: &str) -> bool {
    let lower = arg.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "/quiet"
            | "-quiet"
            | "--quiet"
            | "/q"
            | "-q"
            | "/qn"
            | "/qn+"
            | "/qn-"
            | "/qb"
            | "/qb!"
            | "/qb-"
            | "/qb+"
            | "/qr"
            | "/passive"
            | "-passive"
            | "--passive"
            | "/silent"
            | "-silent"
            | "--silent"
            | "/verysilent"
            | "-verysilent"
            | "--verysilent"
            | "/s"
            | "-s"
            | "/sp-"
            | "-sp-"
            | "/norestart"
            | "-norestart"
            | "--norestart"
    ) {
        return true;
    }
    // InstallShield /v"..." MSI passthrough flags carrying quiet/silent options
    if let Some(rest) = lower
        .strip_prefix("/v")
        .or_else(|| lower.strip_prefix("-v"))
    {
        let inner = rest.trim().trim_matches('"');
        if inner.split_whitespace().any(|tok| {
            matches!(
                tok,
                "/q" | "/qn"
                    | "/qn+"
                    | "/qn-"
                    | "/qb"
                    | "/qb!"
                    | "/qb-"
                    | "/qb+"
                    | "/qr"
                    | "/quiet"
                    | "/passive"
                    | "/silent"
                    | "/norestart"
            )
        }) {
            return true;
        }
    }
    false
}

/// Tokenizes a Windows command line while preserving embedded quotes (e.g. `PROP="a b"`),
/// stripping only outer wrapping quotes from standalone quoted tokens.
fn tokenize_windows_command_preserving_embedded_quotes(input: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                current.push('"');
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
        .into_iter()
        .map(|tok| {
            // Strip outer quotes ONLY when the entire token is wrapped in a single pair of quotes
            // (preserving embedded quotes like `PROPERTY="hello world"` or `/v"/qn"`).
            if tok.len() >= 2 && tok.starts_with('"') && tok.ends_with('"') {
                let inner = &tok[1..tok.len() - 1];
                if !inner.contains('"') {
                    return inner.to_string();
                }
            }
            tok
        })
        .collect()
}

/// Parses a Windows `UninstallString` into `(executable, args, stripped_silent_flags)`,
/// expanding `%VAR%` environment variables and stripping silent/quiet flags so that
/// uninstallers are NEVER run silently without the user seeing them.
pub fn parse_uninstall_command(raw: &str) -> Result<(String, Vec<String>, Vec<String>), String> {
    let expanded = expand_env_strings_win(raw.trim());
    let trimmed = expanded.trim();
    if trimmed.is_empty() {
        return Err("UninstallString is empty".to_string());
    }
    if trimmed.contains('\0') {
        return Err("UninstallString contains NUL byte".to_string());
    }

    let tokens = tokenize_windows_command_preserving_embedded_quotes(trimmed);
    if tokens.is_empty() {
        return Err("Could not parse executable from UninstallString".to_string());
    }

    // Handle unquoted absolute paths with spaces like `C:\Program Files\App\uninstall.exe /arg`
    // ONLY when the first token starts with a drive path (`X:\`), never merging shell wrappers like `cmd /c ...`.
    let first_is_drive_path = {
        let b = tokens[0].as_bytes();
        b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/')
    };
    let (exe, raw_args) = if !trimmed.starts_with('"')
        && first_is_drive_path
        && !tokens[0].to_ascii_lowercase().ends_with(".exe")
    {
        if let Some(exe_idx) = tokens
            .iter()
            .position(|t| t.to_ascii_lowercase().ends_with(".exe"))
        {
            let joined_exe = tokens[..=exe_idx].join(" ");
            let rest = tokens[exe_idx + 1..].to_vec();
            (joined_exe, rest)
        } else {
            (tokens[0].clone(), tokens[1..].to_vec())
        }
    } else {
        (tokens[0].clone(), tokens[1..].to_vec())
    };

    let mut clean_args = Vec::with_capacity(raw_args.len());
    let mut stripped = Vec::new();
    for arg in raw_args {
        if is_silent_uninstall_arg(&arg) {
            stripped.push(arg);
        } else {
            clean_args.push(arg);
        }
    }

    Ok((exe, clean_args, stripped))
}

/// Validates and resolves an uninstaller executable:
/// - Resolves `msiexec[.exe]` and `rundll32[.exe]` strictly under `%SystemRoot%\System32`.
/// - Rejects shell/script interpreters (`cmd.exe`, `powershell.exe`, `mshta.exe`, `.bat`, `.vbs`, etc.).
/// - Requires any other executable to be an existing, non-reparse-point absolute `.exe` path.
pub fn validate_and_resolve_uninstall_exe(exe: &str) -> Result<PathBuf, String> {
    let trimmed = exe.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("Uninstaller executable path is empty or invalid".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let basename = Path::new(trimmed)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| lower.clone());

    if BLOCKED_UNINSTALL_INTERPRETERS.contains(&basename.as_str()) {
        return Err(format!(
            "Blocked: refusing to launch shell/script interpreter '{}' as an uninstaller",
            basename
        ));
    }

    if matches!(lower.as_str(), "msiexec" | "msiexec.exe") {
        return Ok(resolve_system32_exe("msiexec.exe"));
    }
    if matches!(lower.as_str(), "rundll32" | "rundll32.exe") {
        return Ok(resolve_system32_exe("rundll32.exe"));
    }

    let p = Path::new(trimmed);
    if !p.is_absolute() {
        return Err(format!(
            "Blocked: uninstaller executable '{}' must be an absolute path or System32 msiexec/rundll32",
            trimmed
        ));
    }
    if !basename.ends_with(".exe") {
        return Err(format!(
            "Blocked: uninstaller target '{}' must be an .exe binary",
            basename
        ));
    }
    let meta = fs::symlink_metadata(p).map_err(|e| {
        format!(
            "Uninstaller executable '{}' is inaccessible: {}",
            trimmed, e
        )
    })?;
    if !meta.is_file() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(format!(
            "Blocked: uninstaller executable '{}' is not a regular non-reparse-point file",
            trimmed
        ));
    }
    Ok(p.to_path_buf())
}

fn is_safe_embedded_quoted_arg(arg: &str) -> bool {
    if !arg.contains('=') || !arg.contains('"') || arg.starts_with('"') {
        return false;
    }
    let mut in_quotes = false;
    let mut quote_count = 0usize;
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch.is_ascii_control() {
            return false;
        }
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            if backslashes.is_multiple_of(2) {
                in_quotes = !in_quotes;
                quote_count += 1;
            }
            backslashes = 0;
        } else {
            backslashes = 0;
            if ch.is_whitespace() && !in_quotes {
                return false;
            }
        }
    }
    quote_count > 0 && !in_quotes
}

pub(crate) fn quote_win32_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c == '"') {
        return arg.to_string();
    }
    // Preserve arguments with balanced embedded quotes and no unquoted whitespace
    // (e.g. `PROP="hello world"`), while rejecting argument smuggling like `PROP="x" /qn` (HR-06).
    if is_safe_embedded_quoted_arg(arg) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn build_win32_cmdline(exe: &Path, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(quote_win32_arg(&exe.to_string_lossy()));
    for a in args {
        parts.push(quote_win32_arg(a));
    }
    parts.join(" ")
}

/// Spawns `exe` visibly using the interactive Explorer shell's medium-integrity primary token
/// so that an elevated ATLAS process never elevates user-writable `HKCU` uninstallers (SYS-01).
/// Fails closed if the medium-integrity shell token cannot be obtained.
fn spawn_deelevated_via_shell_token(exe: &Path, args: &[String]) -> Result<(), String> {
    #[link(name = "advapi32")]
    extern "system" {
        fn CreateProcessWithTokenW(
            hToken: HANDLE,
            dwLogonFlags: u32,
            lpApplicationName: *const u16,
            lpCommandLine: *mut u16,
            dwCreationFlags: u32,
            lpEnvironment: *const std::ffi::c_void,
            lpCurrentDirectory: *const u16,
            lpStartupInfo: *const STARTUPINFOW,
            lpProcessInformation: *mut PROCESS_INFORMATION,
        ) -> i32;
    }

    unsafe {
        let shell_hwnd = GetShellWindow();
        if shell_hwnd.is_null() {
            return Err(
                "Blocked: cannot de-elevate HKCU uninstaller because Explorer shell window is unavailable"
                    .to_string(),
            );
        }
        let mut shell_pid: u32 = 0;
        GetWindowThreadProcessId(shell_hwnd, &mut shell_pid);
        if shell_pid == 0 {
            return Err(
                "Blocked: cannot resolve Explorer shell PID to de-elevate HKCU uninstaller"
                    .to_string(),
            );
        }

        let shell_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, shell_pid);
        if shell_proc.is_null() {
            return Err(
                "Blocked: cannot open Explorer shell process to de-elevate HKCU uninstaller"
                    .to_string(),
            );
        }

        let mut shell_token: HANDLE = std::ptr::null_mut();
        let opened = OpenProcessToken(shell_proc, TOKEN_DUPLICATE, &mut shell_token);
        CloseHandle(shell_proc);
        if opened == 0 || shell_token.is_null() {
            return Err(
                "Blocked: cannot open Explorer shell token to de-elevate HKCU uninstaller"
                    .to_string(),
            );
        }

        let desired_access = TOKEN_ASSIGN_PRIMARY
            | TOKEN_DUPLICATE
            | TOKEN_QUERY
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_SESSIONID;
        let mut primary_token: HANDLE = std::ptr::null_mut();
        let dup_ok = DuplicateTokenEx(
            shell_token,
            desired_access,
            std::ptr::null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut primary_token,
        );
        CloseHandle(shell_token);
        if dup_ok == 0 || primary_token.is_null() {
            return Err(
                "Blocked: cannot duplicate medium-integrity token to de-elevate HKCU uninstaller"
                    .to_string(),
            );
        }

        let app_wide: Vec<u16> = exe
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let cmdline = build_win32_cmdline(exe, args);
        let mut cmd_wide: Vec<u16> = cmdline.encode_utf16().chain(std::iter::once(0)).collect();
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();

        let created = CreateProcessWithTokenW(
            primary_token,
            0,
            app_wide.as_ptr(),
            cmd_wide.as_mut_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        );
        CloseHandle(primary_token);
        if created == 0 {
            return Err(format!(
                "Failed to launch de-elevated HKCU uninstaller '{}'",
                exe.display()
            ));
        }
        if !pi.hThread.is_null() {
            CloseHandle(pi.hThread);
        }
        if !pi.hProcess.is_null() {
            CloseHandle(pi.hProcess);
        }
        Ok(())
    }
}

/// Configures a Windows `Command` using `raw_arg(quote_win32_arg(arg))` so safe embedded-quote
/// MSI properties (`PROP="a b"`) are transmitted verbatim to `msiexec.exe` without Rust's CRT
/// backslash escaping (`\"`), while unsafe/smuggled arguments remain strictly quoted.
pub(crate) fn configure_uninstall_command(exe: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        for arg in args {
            cmd.raw_arg(quote_win32_arg(arg));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        cmd.args(args);
    }
    cmd
}

/// Looks up the app's `UninstallString` directly from the Windows Registry (never trusting
/// commands from the client) and launches it visibly for the user.
/// When ATLAS is running elevated, `HKCU` uninstallers are strictly de-elevated via the
/// Explorer medium-integrity shell token (failing closed if unavailable).
pub fn launch_app_uninstall(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<UninstallLaunchResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ)
        .map_err(|e| format!("Could not open Uninstall registry root: {}", e))?;
    let app_key = uninstall_root
        .open_subkey_with_flags(subkey, KEY_READ)
        .map_err(|e| format!("Uninstall key '{}' not found: {}", subkey, e))?;

    let display_name: String = app_key
        .get_value("DisplayName")
        .unwrap_or_else(|_| subkey.to_string());
    // Deliberately read UninstallString (NEVER QuietUninstallString).
    let uninstall_str: String = app_key
        .get_value("UninstallString")
        .map_err(|_| format!("Application '{}' has no UninstallString", display_name))?;

    let (exe_raw, args, stripped) = parse_uninstall_command(&uninstall_str)?;
    let resolved_exe = validate_and_resolve_uninstall_exe(&exe_raw)?;

    // Spawn visibly (deliberately NO CREATE_NO_WINDOW).
    // De-elevate HKCU uninstallers whenever ATLAS is elevated (SYS-01).
    if hive == UninstallHive::Hkcu && crate::mft::is_elevated() {
        spawn_deelevated_via_shell_token(&resolved_exe, &args)?;
    } else {
        configure_uninstall_command(&resolved_exe, &args)
            .spawn()
            .map_err(|e| {
                format!(
                    "Failed to launch uninstaller '{}': {}",
                    resolved_exe.display(),
                    e
                )
            })?;
    }

    let session_id = new_session_id();
    let item_id = new_item_id();
    let _ = append_record(
        data_dir,
        &JournalRecord {
            item_id: item_id.clone(),
            session_id: session_id.clone(),
            timestamp: now_rfc3339(),
            action_kind: "uninstall_launch".to_string(),
            original_path: hive.full_key_path(subkey),
            size: 0,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: None,
            restored_item_id: None,
        },
    );

    Ok(UninstallLaunchResult {
        ok: true,
        display_name,
        executable: resolved_exe.to_string_lossy().to_string(),
        args,
        stripped_silent_flags: stripped,
        session_id,
        item_id,
    })
}
