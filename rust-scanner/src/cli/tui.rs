//! Lean, zero-dependency keyboard-driven terminal explorer (`atlas tui [PATH]`).
//!
//! Keys:
//!   j / Down       Move selection down
//!   k / Up         Move selection up
//!   Enter / l      Enter selected directory
//!   Backspace / h  Go to parent directory
//!   d              Preview recycle (dry-run); press 'y' to confirm move to Recycle Bin
//!   q / Esc        Quit cleanly

use crate::action::recycle_paths_with_journal;
use crate::safety::{check_deletable_with_context, to_win32_path, SafetyContext};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct TuiEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub blocked_reason: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TuiState {
    pub cwd: PathBuf,
    pub entries: Vec<TuiEntry>,
    pub selected: usize,
    pub scroll: usize,
    pub status_msg: String,
    pub pending_recycle: Option<PathBuf>,
    pub should_quit: bool,
}

impl TuiState {
    pub fn new(start_dir: PathBuf, data_dir: &Path) -> Self {
        let mut s = Self {
            cwd: start_dir,
            entries: Vec::new(),
            selected: 0,
            scroll: 0,
            status_msg: "j/k move  Enter open  Backspace up  d recycle (dry-run first)  q quit"
                .to_string(),
            pending_recycle: None,
            should_quit: false,
        };
        s.reload(data_dir);
        s
    }

    pub fn reload(&mut self, data_dir: &Path) {
        let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
        let mut list = Vec::new();
        if let Ok(rd) = fs::read_dir(to_win32_path(&self.cwd)) {
            for entry in rd.flatten().take(500) {
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                let Ok(meta) = fs::symlink_metadata(to_win32_path(&p)) else {
                    continue;
                };
                if crate::platform::is_reparse_or_symlink(&meta) {
                    continue;
                }
                let is_dir = meta.is_dir();
                let size_bytes = if is_dir { 0 } else { meta.len() };
                let blocked_reason = check_deletable_with_context(&p, &safety_ctx)
                    .err()
                    .map(|r| r.code.to_string());
                list.push(TuiEntry {
                    name,
                    path: p,
                    is_dir,
                    size_bytes,
                    blocked_reason,
                });
            }
        }
        list.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| b.size_bytes.cmp(&a.size_bytes))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.entries = list;
        if self.selected >= self.entries.len() {
            self.selected = self.entries.len().saturating_sub(1);
        }
        self.scroll = self.scroll.min(self.selected);
    }

    pub fn handle_key(&mut self, key: TuiKey, data_dir: &Path) {
        if let Some(target) = self.pending_recycle.clone() {
            match key {
                TuiKey::Char('y') | TuiKey::Char('Y') => {
                    self.pending_recycle = None;
                    let paths = vec![target.to_string_lossy().to_string()];
                    let outcome = recycle_paths_with_journal(&paths, Some(data_dir), None);
                    let moved = outcome
                        .get("moved_count")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    if moved > 0 {
                        self.status_msg = format!("Recycled: {}", target.display());
                        self.reload(data_dir);
                    } else if let Some(err) = outcome.get("error").and_then(|v| v.as_str()) {
                        self.status_msg = format!("Failed: {err}");
                    } else if let Some(err) = outcome
                        .get("results")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .and_then(|r| r.get("error"))
                        .and_then(|v| v.as_str())
                    {
                        self.status_msg = format!("Blocked/Failed: {err}");
                    } else {
                        self.status_msg = "Recycle made no changes.".to_string();
                    }
                }
                _ => {
                    self.pending_recycle = None;
                    self.status_msg = "Cancelled recycle preview.".to_string();
                }
            }
            return;
        }

        match key {
            TuiKey::Quit => self.should_quit = true,
            TuiKey::Down => {
                if self.selected + 1 < self.entries.len() {
                    self.selected += 1;
                }
            }
            TuiKey::Up => {
                self.selected = self.selected.saturating_sub(1);
            }
            TuiKey::Enter => {
                if let Some(entry) = self.entries.get(self.selected) {
                    if entry.is_dir {
                        self.cwd = entry.path.clone();
                        self.selected = 0;
                        self.scroll = 0;
                        self.reload(data_dir);
                    }
                }
            }
            TuiKey::Back => {
                if let Some(parent) = self.cwd.parent().map(Path::to_path_buf) {
                    if parent != self.cwd {
                        self.cwd = parent;
                        self.selected = 0;
                        self.scroll = 0;
                        self.reload(data_dir);
                    }
                }
            }
            TuiKey::Delete => {
                if let Some(entry) = self.entries.get(self.selected) {
                    if let Some(ref code) = entry.blocked_reason {
                        self.status_msg = format!("BLOCKED ({code}): {}", entry.name);
                    } else {
                        self.status_msg = format!(
                            "DRY-RUN Recycle '{}'? Press 'y' to send to Recycle Bin, any other key cancels.",
                            entry.name
                        );
                        self.pending_recycle = Some(entry.path.clone());
                    }
                }
            }
            TuiKey::Char(_) | TuiKey::Other => {}
        }
    }

    pub fn render_frame(&self, rows: usize) -> String {
        let mut out = String::with_capacity(2048);
        out.push_str("\x1b[2J\x1b[H");
        out.push_str(&format!("ATLAS TUI  |  {}\r\n", self.cwd.display()));
        out.push_str(
            "------------------------------------------------------------------------\r\n",
        );
        let list_rows = rows.saturating_sub(4).max(5);
        let max_bytes = self
            .entries
            .iter()
            .map(|e| e.size_bytes)
            .max()
            .unwrap_or(1)
            .max(1);
        let start = if self.selected >= self.scroll + list_rows {
            self.selected + 1 - list_rows
        } else {
            self.scroll.min(self.selected)
        };
        for (idx, entry) in self.entries.iter().enumerate().skip(start).take(list_rows) {
            let cursor = if idx == self.selected { ">" } else { " " };
            let kind = if entry.is_dir { "[DIR]" } else { "     " };
            let size = if entry.is_dir {
                "       -".to_string()
            } else {
                format_bytes(entry.size_bytes)
            };
            let bar_len = ((entry.size_bytes as f64 / max_bytes as f64) * 10.0).round() as usize;
            let bar: String = "#".repeat(bar_len.min(10));
            let badge = if entry.blocked_reason.is_some() {
                "BLOCKED"
            } else {
                "OK"
            };
            let name_trim: String = entry.name.chars().take(36).collect();
            out.push_str(&format!(
                "{cursor} {kind} {size:>8} [{bar:<10}] {badge:<7} {name_trim}\r\n"
            ));
        }
        if self.entries.is_empty() {
            out.push_str("  (empty directory)\r\n");
        }
        out.push_str(
            "------------------------------------------------------------------------\r\n",
        );
        out.push_str(&self.status_msg);
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuiKey {
    Up,
    Down,
    Enter,
    Back,
    Delete,
    Quit,
    Char(char),
    Other,
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1}G", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1}M", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1}K", bytes as f64 / 1024.0)
    } else {
        format!("{bytes}B")
    }
}

#[cfg(target_os = "windows")]
pub fn run_tui(start_dir: &Path, data_dir: &Path) -> Result<(), String> {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, ReadConsoleInputW, SetConsoleMode, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, INPUT_RECORD, KEY_EVENT, STD_INPUT_HANDLE,
    };

    struct ConsoleModeGuard {
        handle: *mut core::ffi::c_void,
        orig: u32,
    }
    impl Drop for ConsoleModeGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = SetConsoleMode(self.handle, self.orig);
            }
        }
    }

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() {
        return Err("No interactive console stdin available for `atlas tui`".to_string());
    }
    let mut orig_mode: u32 = 0;
    if unsafe { GetConsoleMode(handle, &mut orig_mode) } == 0 {
        return Err("`atlas tui` requires an interactive Windows terminal".to_string());
    }
    let _guard = ConsoleModeGuard {
        handle,
        orig: orig_mode,
    };
    let raw_mode = orig_mode & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
    unsafe {
        let _ = SetConsoleMode(handle, raw_mode);
    }

    let mut state = TuiState::new(start_dir.to_path_buf(), data_dir);
    let mut stdout = io::stdout();

    while !state.should_quit {
        let frame = state.render_frame(24);
        let _ = stdout.write_all(frame.as_bytes());
        let _ = stdout.flush();

        let mut rec: INPUT_RECORD = unsafe { std::mem::zeroed() };
        let mut read: u32 = 0;
        let ok = unsafe { ReadConsoleInputW(handle, &mut rec, 1, &mut read) };
        if ok == 0 || read == 0 {
            break;
        }
        if rec.EventType != KEY_EVENT as u16 {
            continue;
        }
        let ke = unsafe { rec.Event.KeyEvent };
        if ke.bKeyDown == 0 {
            continue;
        }
        let ch = unsafe { ke.uChar.UnicodeChar };
        let key = match (ke.wVirtualKeyCode, char::from_u32(ch as u32)) {
            (0x1B, _) => TuiKey::Quit,  // VK_ESCAPE
            (0x0D, _) => TuiKey::Enter, // VK_RETURN
            (0x08, _) => TuiKey::Back,  // VK_BACK
            (0x26, _) => TuiKey::Up,    // VK_UP
            (0x28, _) => TuiKey::Down,  // VK_DOWN
            (0x25, _) => TuiKey::Back,  // VK_LEFT
            (0x27, _) => TuiKey::Enter, // VK_RIGHT
            (_, Some('j')) | (_, Some('J')) => TuiKey::Down,
            (_, Some('k')) | (_, Some('K')) => TuiKey::Up,
            (_, Some('l')) | (_, Some('L')) => TuiKey::Enter,
            (_, Some('h')) | (_, Some('H')) => TuiKey::Back,
            (_, Some('d')) | (_, Some('D')) => TuiKey::Delete,
            (_, Some('q')) | (_, Some('Q')) => TuiKey::Quit,
            (_, Some(c)) => TuiKey::Char(c),
            _ => TuiKey::Other,
        };
        state.handle_key(key, data_dir);
    }
    let _ = stdout.write_all(b"\x1b[2J\x1b[H");
    let _ = stdout.flush();
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn run_tui(_start_dir: &Path, _data_dir: &Path) -> Result<(), String> {
    Err("Interactive TUI console mode is currently implemented for Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_navigation_and_dry_run_recycle_prompt() {
        let root = std::env::temp_dir().join(format!(
            "atlas_tui_test_{}_{}",
            std::process::id(),
            crate::journal::new_session_id()
        ));
        let sub = root.join("sub");
        let data = root.join("data");
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join("big.tmp"), vec![0u8; 2048]).unwrap();
        fs::write(sub.join("inside.txt"), b"hi").unwrap();

        let mut st = TuiState::new(root.clone(), &data);
        assert!(st.entries.len() >= 2);
        // Directory sorts first
        assert!(st.entries[0].is_dir);
        st.handle_key(TuiKey::Enter, &data);
        assert_eq!(st.cwd, sub);
        assert_eq!(st.entries.len(), 1);

        st.handle_key(TuiKey::Back, &data);
        assert_eq!(st.cwd, root);

        // Move to big.tmp, press Delete -> enters dry-run confirmation
        st.handle_key(TuiKey::Down, &data);
        st.handle_key(TuiKey::Delete, &data);
        if st.pending_recycle.is_some() {
            // Press 'n' -> cancels without deleting
            st.handle_key(TuiKey::Char('n'), &data);
            assert!(st.pending_recycle.is_none());
            assert!(root.join("big.tmp").exists());
        }

        let frame = st.render_frame(20);
        assert!(frame.contains("ATLAS TUI"));

        st.handle_key(TuiKey::Quit, &data);
        assert!(st.should_quit);

        let _ = fs::remove_dir_all(&root);
    }
}
