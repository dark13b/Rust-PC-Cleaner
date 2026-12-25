use crate::i18n::{t, Lang};
use gpui::actions;
use std::sync::{Mutex, OnceLock};

actions!(
    atlas_desktop,
    [
        NavOverview,
        NavCleaners,
        NavStorage,
        NavFiles,
        NavDuplicates,
        NavForgotten,
        NavDevWorkspace,
        NavAppsStartup,
        NavSystemHealth,
        NavSecurityPrivacy,
        NavPlanner,
        NavHistory,
        NavSettings,
        ToggleCommandPalette,
        ToggleDarkMode,
        ToggleHighContrast,
        ReloadData,
        TreemapUp,
        DismissModal,
        FocusNext,
        FocusPrev,
        ActivateFocused,
        QuitApp,
    ]
);

/// Ordered keyboard-focus targets across the sidebar and topbar chrome (`Tab` / `Shift+Tab` / `Enter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChromeFocusTarget {
    NavTab(NavTab),
    TopbarDriveFocus,
    TopbarPalette,
    TopbarDarkToggle,
    TopbarHighContrast,
    TopbarLangMenu,
    TopbarScan,
}

static CHROME_FOCUS: OnceLock<Mutex<Option<ChromeFocusTarget>>> = OnceLock::new();

fn chrome_focus_slot() -> &'static Mutex<Option<ChromeFocusTarget>> {
    CHROME_FOCUS.get_or_init(|| Mutex::new(None))
}

/// Returns the ordered keyboard Tab traversal targets for the current navigation mode.
pub fn chrome_focus_targets(advanced_mode: bool) -> Vec<ChromeFocusTarget> {
    let mut targets: Vec<ChromeFocusTarget> = NavTab::visible_tabs(advanced_mode)
        .iter()
        .copied()
        .map(ChromeFocusTarget::NavTab)
        .collect();
    targets.extend_from_slice(&[
        ChromeFocusTarget::TopbarDriveFocus,
        ChromeFocusTarget::TopbarPalette,
        ChromeFocusTarget::TopbarDarkToggle,
        ChromeFocusTarget::TopbarHighContrast,
        ChromeFocusTarget::TopbarLangMenu,
        ChromeFocusTarget::TopbarScan,
    ]);
    targets
}

/// Pure focus-stepping helper for Tab (`forward = true`) and Shift+Tab (`forward = false`).
pub fn step_chrome_focus_from(
    current: Option<ChromeFocusTarget>,
    advanced_mode: bool,
    forward: bool,
) -> ChromeFocusTarget {
    let targets = chrome_focus_targets(advanced_mode);
    debug_assert!(!targets.is_empty());
    match current.and_then(|cur| targets.iter().position(|t| *t == cur)) {
        Some(idx) => {
            if forward {
                targets[(idx + 1) % targets.len()]
            } else if idx == 0 {
                targets[targets.len() - 1]
            } else {
                targets[idx - 1]
            }
        }
        None => {
            if forward {
                targets[0]
            } else {
                targets[targets.len() - 1]
            }
        }
    }
}

pub fn current_chrome_focus() -> Option<ChromeFocusTarget> {
    *chrome_focus_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn set_chrome_focus(target: Option<ChromeFocusTarget>) {
    *chrome_focus_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = target;
}

pub fn clear_chrome_focus() {
    set_chrome_focus(None);
}

#[allow(dead_code)]
pub fn step_chrome_focus(advanced_mode: bool, forward: bool) -> ChromeFocusTarget {
    let mut guard = chrome_focus_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let next = step_chrome_focus_from(*guard, advanced_mode, forward);
    *guard = Some(next);
    next
}

/// Top-level navigation tabs matching `dashboard/src/App.tsx`.
/// - Simple Mode displays 4 calm items: Overview (Quick Clean), Storage (Disk Map),
///   Duplicates, and History (Undo & Settings).
/// - Advanced Mode displays all 13 tabs across 5 sidebar groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavTab {
    Overview,
    Cleaners,
    Storage,
    Files,
    Duplicates,
    Forgotten,
    DevWorkspace,
    AppsStartup,
    SystemHealth,
    SecurityPrivacy,
    Planner,
    History,
    Settings,
}

impl NavTab {
    pub const ALL: [NavTab; 13] = [
        NavTab::Overview,
        NavTab::Cleaners,
        NavTab::Storage,
        NavTab::Files,
        NavTab::Duplicates,
        NavTab::Forgotten,
        NavTab::DevWorkspace,
        NavTab::AppsStartup,
        NavTab::SystemHealth,
        NavTab::SecurityPrivacy,
        NavTab::Planner,
        NavTab::History,
        NavTab::Settings,
    ];

    /// Calm 4-item navigation used in Simple Mode (`advanced_mode == false`).
    pub const SIMPLE_MODE_TABS: [NavTab; 4] = [
        NavTab::Overview,
        NavTab::Storage,
        NavTab::Duplicates,
        NavTab::History,
    ];

    pub fn visible_tabs(advanced_mode: bool) -> &'static [NavTab] {
        if advanced_mode {
            &Self::ALL
        } else {
            &Self::SIMPLE_MODE_TABS
        }
    }

    /// English default label (kept for convenience & backwards compatibility).
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        self.label_for(Lang::En, true)
    }

    /// Localized label respecting Simple vs Advanced mode.
    pub fn label_for(self, lang: Lang, advanced_mode: bool) -> &'static str {
        if !advanced_mode {
            return match self {
                NavTab::Overview => t(lang, "nav.simple.quickClean"),
                NavTab::Storage => t(lang, "nav.simple.diskMap"),
                NavTab::Duplicates => t(lang, "nav.duplicates"),
                NavTab::History => t(lang, "nav.simple.undoSettings"),
                _ => self.label_for(lang, true),
            };
        }
        match self {
            NavTab::Overview => t(lang, "nav.command"),
            NavTab::Cleaners => t(lang, "nav.cleaners"),
            NavTab::Storage => t(lang, "nav.storage"),
            NavTab::Files => t(lang, "nav.files"),
            NavTab::Duplicates => t(lang, "nav.duplicates"),
            NavTab::Forgotten => t(lang, "nav.forgotten"),
            NavTab::DevWorkspace => t(lang, "nav.devWorkspace"),
            NavTab::AppsStartup => t(lang, "nav.appsStartup"),
            NavTab::SystemHealth => t(lang, "nav.systemHealth"),
            NavTab::SecurityPrivacy => t(lang, "nav.security"),
            NavTab::Planner => t(lang, "nav.cleanup"),
            NavTab::History => t(lang, "nav.history"),
            NavTab::Settings => t(lang, "nav.settings"),
        }
    }

    #[allow(dead_code)]
    pub fn section_group(self) -> &'static str {
        self.section_group_for(Lang::En)
    }

    pub fn section_group_for(self, lang: Lang) -> &'static str {
        match self {
            NavTab::Overview | NavTab::Cleaners => t(lang, "navGroup.overview"),
            NavTab::Storage | NavTab::Files | NavTab::Duplicates | NavTab::Forgotten => {
                t(lang, "navGroup.storage")
            }
            NavTab::DevWorkspace => t(lang, "navGroup.dev"),
            NavTab::AppsStartup | NavTab::SystemHealth | NavTab::SecurityPrivacy => {
                t(lang, "navGroup.system")
            }
            NavTab::Planner | NavTab::History | NavTab::Settings => t(lang, "navGroup.action"),
        }
    }

    pub fn icon_glyph(self) -> &'static str {
        match self {
            NavTab::Overview => "◉",
            NavTab::Cleaners => "✦",
            NavTab::Storage => "◫",
            NavTab::Files => "▤",
            NavTab::Duplicates => "⧉",
            NavTab::Forgotten => "◷",
            NavTab::DevWorkspace => "⌘",
            NavTab::AppsStartup => "⚡",
            NavTab::SystemHealth => "✚",
            NavTab::SecurityPrivacy => "⛨",
            NavTab::Planner => "☑",
            NavTab::History => "↺",
            NavTab::Settings => "⚙",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            NavTab::Overview => "Ctrl+1",
            NavTab::Storage => "Ctrl+2",
            NavTab::Duplicates => "Ctrl+3",
            NavTab::Cleaners => "Ctrl+4",
            NavTab::History => "Ctrl+5",
            NavTab::Settings => "Ctrl+6",
            NavTab::Files => "Ctrl+7",
            NavTab::Forgotten => "Ctrl+8",
            NavTab::AppsStartup => "Ctrl+9",
            NavTab::DevWorkspace
            | NavTab::SystemHealth
            | NavTab::SecurityPrivacy
            | NavTab::Planner => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_mode_keeps_four_calm_tabs_and_advanced_exposes_five_groups() {
        assert_eq!(NavTab::SIMPLE_MODE_TABS.len(), 4);
        assert_eq!(NavTab::ALL.len(), 13);
        assert_eq!(NavTab::visible_tabs(false), &NavTab::SIMPLE_MODE_TABS);
        assert_eq!(NavTab::visible_tabs(true), &NavTab::ALL);

        let mut groups: Vec<&str> = Vec::new();
        for tab in NavTab::ALL {
            let g = tab.section_group_for(Lang::En);
            if groups.last().copied() != Some(g) {
                groups.push(g);
            }
        }
        assert_eq!(groups.len(), 5);
    }

    #[test]
    fn chrome_focus_traversal_wraps_cleanly_in_simple_and_advanced_modes() {
        let simple = chrome_focus_targets(false);
        assert_eq!(simple.len(), 4 + 6);
        assert_eq!(
            step_chrome_focus_from(None, false, true),
            ChromeFocusTarget::NavTab(NavTab::Overview)
        );
        assert_eq!(
            step_chrome_focus_from(None, false, false),
            ChromeFocusTarget::TopbarScan
        );
        assert_eq!(
            step_chrome_focus_from(Some(ChromeFocusTarget::TopbarScan), false, true),
            ChromeFocusTarget::NavTab(NavTab::Overview)
        );
        assert_eq!(
            step_chrome_focus_from(
                Some(ChromeFocusTarget::NavTab(NavTab::Overview)),
                false,
                false
            ),
            ChromeFocusTarget::TopbarScan
        );
        // Switching to Simple Mode while focused on an Advanced-only tab recovers cleanly
        assert_eq!(
            step_chrome_focus_from(
                Some(ChromeFocusTarget::NavTab(NavTab::DevWorkspace)),
                false,
                true
            ),
            ChromeFocusTarget::NavTab(NavTab::Overview)
        );

        let advanced = chrome_focus_targets(true);
        assert_eq!(advanced.len(), 13 + 6);
        assert_eq!(
            step_chrome_focus_from(
                Some(ChromeFocusTarget::NavTab(NavTab::Settings)),
                true,
                true
            ),
            ChromeFocusTarget::TopbarDriveFocus
        );
    }
}
