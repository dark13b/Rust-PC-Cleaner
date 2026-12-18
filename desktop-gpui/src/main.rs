mod app;
mod backend;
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
    DismissModal, NavCleaners, NavDuplicates, NavHistory, NavOverview, NavSettings, NavStorage,
    QuitApp, ReloadData, ToggleHighContrast,
};
use std::env;

fn main() {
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
            KeyBinding::new("ctrl-h", ToggleHighContrast, None),
            KeyBinding::new("ctrl-r", ReloadData, None),
            KeyBinding::new("escape", DismissModal, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
        ]);

        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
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
