mod app;
mod arabic;
mod backend;
mod i18n;
mod locales;
mod nav;
mod single_instance;
mod theme;
mod views;

use app::AtlasDesktopApp;
use backend::LaunchConfig;
use gpui::{
    prelude::*, px, size, App, Application, Bounds, KeyBinding, TitlebarOptions, WindowBounds,
    WindowOptions,
};
use nav::{
    ActivateFocused, DismissModal, FocusNext, FocusPrev, NavAppsStartup, NavCleaners,
    NavDuplicates, NavFiles, NavForgotten, NavHistory, NavOverview, NavSettings, NavStorage,
    QuitApp, ReloadData, ToggleCommandPalette, ToggleDarkMode, ToggleHighContrast, TreemapUp,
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
    // Let packaging exercise the Windows loader without starting a tray or GPU session.
    if args.len() == 2 && args[1] == "--version" {
        println!("atlas-desktop {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let config = LaunchConfig::from_args(&args);

    let seed = config.data_dir.to_string_lossy().to_ascii_lowercase();
    let activation_req = if let Some(ref p) = config.check_locks_path {
        Some(single_instance::ActivationRequest::CheckLocks(p.clone()))
    } else {
        config
            .focus_path
            .as_ref()
            .map(|p| single_instance::ActivationRequest::FocusPath(p.clone()))
    };
    let single_guard = match single_instance::SingleInstanceGuard::acquire_with_activation(
        &seed,
        activation_req.as_ref(),
    ) {
        single_instance::AcquireOutcome::Primary(g) => g,
        single_instance::AcquireOutcome::AlreadyRunning => {
            return;
        }
    };
    let focus_rx = single_guard.spawn_focus_listener();
    let tray = single_instance::spawn_tray_thread();

    Application::new().run(move |cx: &mut App| {
        let _keep_guard = single_guard;
        let tray_handle = tray;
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
            KeyBinding::new("tab", FocusNext, None),
            KeyBinding::new("shift-tab", FocusPrev, None),
            KeyBinding::new("enter", ActivateFocused, Some("AtlasChromeFocus")),
            KeyBinding::new("space", ActivateFocused, Some("AtlasChromeFocus")),
            KeyBinding::new("escape", DismissModal, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
        ]);

        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
            cx,
        );
        let cfg = config.clone();
        let win_handle = cx.open_window(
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
        if let Ok(wh) = win_handle {
            let focus_rx = focus_rx;
            let tray_handle = tray_handle;
            cx.spawn(async move |cx| loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(120))
                    .await;
                let mut should_focus = false;
                let mut activations: Vec<single_instance::ActivationRequest> = Vec::new();
                if let Some(rx) = focus_rx.as_ref() {
                    while let Ok(req) = rx.try_recv() {
                        should_focus = true;
                        if req != single_instance::ActivationRequest::FocusOnly {
                            activations.push(req);
                        }
                    }
                }
                let mut should_scan = false;
                let mut should_quit = false;
                while let Ok(action) = tray_handle.rx.try_recv() {
                    match action {
                        single_instance::TrayAction::Open => should_focus = true,
                        single_instance::TrayAction::QuickScan => {
                            should_focus = true;
                            should_scan = true;
                        }
                        single_instance::TrayAction::Exit => should_quit = true,
                    }
                }
                if should_quit {
                    let _ = cx.update(|cx| cx.quit());
                    break;
                }
                if should_focus || should_scan || !activations.is_empty() {
                    let _ = wh.update(cx, |app, window, cx| {
                        if should_focus {
                            window.activate_window();
                            cx.activate(true);
                        }
                        for req in activations.drain(..) {
                            app.handle_activation_request(req, cx);
                        }
                        if should_scan {
                            app.trigger_storage_scan(cx);
                        }
                    });
                }
            })
            .detach();
        }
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
