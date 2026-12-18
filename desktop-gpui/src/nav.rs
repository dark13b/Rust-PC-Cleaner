use crate::i18n::{t, Lang};
use gpui::actions;

actions!(
    atlas_desktop,
    [
        NavOverview,
        NavCleaners,
        NavStorage,
        NavFiles,
        NavDuplicates,
        NavForgotten,
        NavAppsStartup,
        NavPlanner,
        NavHistory,
        NavSettings,
        ToggleCommandPalette,
        ToggleDarkMode,
        ToggleHighContrast,
        ReloadData,
        TreemapUp,
        DismissModal,
        QuitApp,
    ]
);

/// Top-level navigation tabs matching `dashboard/src/App.tsx`.
/// - Simple Mode displays 4 calm items: Overview (Quick Clean), Storage (Disk Map),
///   Duplicates, and History (Undo & Settings).
/// - Advanced Mode displays all 10 grouped sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavTab {
    Overview,
    Cleaners,
    Storage,
    Files,
    Duplicates,
    Forgotten,
    AppsStartup,
    Planner,
    History,
    Settings,
}

impl NavTab {
    pub const ALL: [NavTab; 10] = [
        NavTab::Overview,
        NavTab::Cleaners,
        NavTab::Storage,
        NavTab::Files,
        NavTab::Duplicates,
        NavTab::Forgotten,
        NavTab::AppsStartup,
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
            NavTab::AppsStartup => t(lang, "nav.appsStartup"),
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
            NavTab::AppsStartup => t(lang, "navGroup.system"),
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
            NavTab::AppsStartup => "⚡",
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
            NavTab::Planner => "",
        }
    }
}
