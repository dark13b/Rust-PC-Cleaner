use gpui::actions;

actions!(
    atlas_desktop,
    [
        NavOverview,
        NavStorage,
        NavDuplicates,
        NavCleaners,
        NavHistory,
        NavSettings,
        ToggleHighContrast,
        ReloadData,
        DismissModal,
        QuitApp,
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTab {
    Overview,
    Storage,
    Duplicates,
    Cleaners,
    History,
    Settings,
}

impl NavTab {
    pub const ALL: [NavTab; 6] = [
        NavTab::Overview,
        NavTab::Storage,
        NavTab::Duplicates,
        NavTab::Cleaners,
        NavTab::History,
        NavTab::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NavTab::Overview => "Command Center",
            NavTab::Storage => "Storage Explorer",
            NavTab::Duplicates => "Duplicate Finder",
            NavTab::Cleaners => "Cleaners & Organizer",
            NavTab::History => "History & Undo",
            NavTab::Settings => "Settings & AI",
        }
    }

    pub fn section_group(self) -> &'static str {
        match self {
            NavTab::Overview | NavTab::Storage | NavTab::Duplicates => "DISCOVERY & STORAGE",
            NavTab::Cleaners | NavTab::History => "CLEANUP & SAFETY",
            NavTab::Settings => "SYSTEM",
        }
    }

    pub fn icon_glyph(self) -> &'static str {
        match self {
            NavTab::Overview => "◉",
            NavTab::Storage => "◫",
            NavTab::Duplicates => "⧉",
            NavTab::Cleaners => "✦",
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
        }
    }
}
