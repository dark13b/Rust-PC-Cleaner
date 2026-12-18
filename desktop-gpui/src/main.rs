mod app;
mod backend;
mod i18n;
mod locales;
mod nav;
mod theme;
mod views;

use app::AtlasDesktopApp;
use backend::LaunchConfig;
use gpui::{
    prelude::*, px, size, App, Application, Bounds, KeyBinding, TitlebarOptions, WindowBounds,
    WindowOptions,
};
use nav::{
    DismissModal, NavAppsStartup, NavCleaners, NavDuplicates, NavFiles, NavForgotten, NavHistory,
    NavOverview, NavSettings, NavStorage, QuitApp, ReloadData, ToggleCommandPalette,
    ToggleDarkMode, ToggleHighContrast, TreemapUp,
};
use std::env;

#[cfg(windows)]
fn harden_dll_search_order() {
    // LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000) restricts implicit DLL searches to
    // APPLICATION_DIR, SYSTEM32, and USER_DIRS — blocking CWD and PATH hijacking
    // while keeping portable companion DLLs (d3dcompiler_47, vcruntime) and GPU drivers loadable.
    const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetDefaultDllDirectories(directory_flags: u32) -> i32;
        fn SetDllDirectoryW(path_name: *const u16) -> i32;
    }
    // SAFETY: Both Win32 APIs take a process-global constant / a valid NUL-terminated
    // empty UTF-16 string to remove CWD from the DLL search path without breaking
    // application-directory or GPU driver DLLs loaded by GPUI.
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        let empty_wide: [u16; 1] = [0];
        let _ = SetDllDirectoryW(empty_wide.as_ptr());
    }
}

#[cfg(not(windows))]
fn harden_dll_search_order() {}

const DEFAULT_WINDOW_WIDTH: f32 = 1220.0;
const DEFAULT_WINDOW_HEIGHT: f32 = 720.0;

fn main() {
    harden_dll_search_order();

    let args: Vec<String> = env::args().collect();
    let config = LaunchConfig::from_args(&args);

    Application::new().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-1", NavOverview, None),
            KeyBinding::new("ctrl-2", NavStorage, None),
            KeyBinding::new("ctrl-3", NavDuplicates, None),
            KeyBinding::new("ctrl-4", NavCleaners, None),
            KeyBinding::new("ctrl-5", NavHistory, None),
            KeyBinding::new("ctrl-6", NavSettings, None),
            KeyBinding::new("ctrl-7", NavFiles, None),
            KeyBinding::new("ctrl-8", NavForgotten, None),
            KeyBinding::new("ctrl-9", NavAppsStartup, None),
            KeyBinding::new("ctrl-k", ToggleCommandPalette, None),
            KeyBinding::new("ctrl-d", ToggleDarkMode, None),
            KeyBinding::new("ctrl-h", ToggleHighContrast, None),
            KeyBinding::new("ctrl-r", ReloadData, None),
            KeyBinding::new("alt-left", TreemapUp, None),
            KeyBinding::new("escape", DismissModal, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
        ]);

        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        let cfg = config.clone();
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("ATLAS — System Intelligence".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| AtlasDesktopApp::new(cfg, cx));
                let handle = view.read(cx).focus_handle.clone();
                window.focus(&handle);
                view
            },
        );
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_window_fits_common_laptop_viewport() {
        const {
            assert!(DEFAULT_WINDOW_WIDTH <= 1280.0);
            assert!(DEFAULT_WINDOW_HEIGHT <= 720.0);
        }
    }

    #[test]
    fn dll_search_order_hardening_runs_cleanly() {
        harden_dll_search_order();
    }
}
