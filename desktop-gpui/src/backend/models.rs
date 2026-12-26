#![allow(dead_code)]

use atlas_scanner::action::StoredPlan;
use atlas_scanner::ai_advisor::AiConfig;
use atlas_scanner::cleaners::AllCleanersReport;
use atlas_scanner::journal::HistoryResponse;
use atlas_scanner::settings::AtlasSettings;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default)]
pub struct SummarySnapshot {
    pub generated_at: String,
    pub machine_name: String,
    pub machine_model: String,
    pub os_caption: String,
    pub overall_score: f64,
    pub storage_score: f64,
    pub hardware_score: f64,
    pub os_score: f64,
    pub security_score: f64,
    pub performance_score: f64,
    pub dev_score: f64,
    pub drives_scanned: u64,
    pub files_inspected: u64,
    pub total_capacity_gb: f64,
    pub total_used_gb: f64,
    pub total_free_gb: f64,
    pub estimated_recoverable_gb: f64,
    pub low_risk_recoverable_gb: f64,
    pub moderate_risk_recoverable_gb: f64,
    pub archive_recoverable_gb: f64,
    pub verified_duplicate_groups: u64,
    pub verified_duplicate_files: u64,
    pub critical_issues_total: u64,
    pub installed_apps_count: u64,
    pub protected_pro_files: u64,
    pub inaccessible_dirs: u64,
    pub admin_elevated: bool,
}

#[derive(Clone, Debug)]
pub struct DriveItem {
    pub root: String,
    pub total_gb: f64,
    pub used_gb: f64,
    pub free_gb: f64,
    pub used_pct: f64,
}

#[derive(Clone, Debug)]
pub struct FolderItem {
    pub path: String,
    pub bytes: u64,
    pub gb: f64,
    pub files: u64,
}

#[derive(Clone, Debug, Default)]
pub struct StorageTreeNode {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub gb: f64,
    pub files: u64,
    pub children: Vec<StorageTreeNode>,
}

#[derive(Clone, Debug)]
pub struct SpecialBucketItem {
    pub bucket: String,
    pub count: u64,
    pub bytes: u64,
    pub gb: f64,
}

#[derive(Clone, Debug)]
pub struct CategoryItem {
    pub category: String,
    pub bytes: u64,
    pub gb: f64,
    pub count: u64,
}

#[derive(Clone, Debug)]
pub struct LargeFileItem {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub mb: f64,
    pub gb: f64,
    pub ext: String,
    pub mtime: String,
    pub category: String,
    pub exists_verified: bool,
}

#[derive(Clone, Debug)]
pub struct DuplicateFileEntry {
    pub name: String,
    pub path: String,
    pub is_recommended_keep: bool,
    pub mtime: String,
    pub age_days: Option<u64>,
    pub width: Option<usize>,
    pub height: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct DuplicateGroupItem {
    pub hash: String,
    pub file_size_bytes: u64,
    pub recoverable_bytes: u64,
    pub copies: usize,
    pub category: String,
    pub files: Vec<DuplicateFileEntry>,
}

#[derive(Clone, Debug)]
pub struct DuplicateFolderItem {
    pub merkle_hash: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub total_mb: f64,
    pub recoverable_bytes: u64,
    pub recoverable_mb: f64,
    pub folders: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ClutterCategorySummary {
    pub key: String,
    pub label: String,
    pub count: u64,
    pub bytes: u64,
    pub gb: f64,
}

#[derive(Clone, Debug, Default)]
pub struct UnnecessaryFilesSummary {
    pub categories: Vec<ClutterCategorySummary>,
    pub empty_dirs_count: u64,
}

#[derive(Clone, Debug)]
pub struct AgeBucketItem {
    pub key: String,
    pub label: String,
    pub count: u64,
    pub bytes: u64,
    pub gb: f64,
}

#[derive(Clone, Debug)]
pub struct ForgottenFileItem {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub mb: f64,
    pub age_days: u64,
    pub ext: String,
    pub mtime: String,
    pub classification: String,
    pub is_protected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ForgottenFilesDataset {
    pub age_buckets: Vec<AgeBucketItem>,
    pub large_forgotten_files: Vec<ForgottenFileItem>,
}

#[derive(Clone, Debug)]
pub struct InstalledAppItem {
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub install_date: Option<String>,
    pub install_location: Option<String>,
    pub estimated_size_mb: Option<f64>,
    pub registry_hive: String,
    pub registry_subkey: String,
    pub has_uninstall_string: bool,
}

#[derive(Clone, Debug)]
pub struct OverlappingSoftwareItem {
    pub category: String,
    pub count: usize,
    pub apps: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ApplicationsDataset {
    pub total_installed_apps: usize,
    pub startup_entries_count: usize,
    pub overlapping_categories_count: usize,
    pub updates_available_count: usize,
    pub applications: Vec<InstalledAppItem>,
    pub overlapping_software: Vec<OverlappingSoftwareItem>,
}

#[derive(Clone, Debug)]
pub struct CleanupPlanActionItem {
    pub id: String,
    pub title: String,
    pub category: String,
    pub risk: String,
    pub risk_tier: String,
    pub timeline: String,
    pub recoverable_gb: f64,
    pub confidence: String,
    pub what_changes: String,
    pub why_recommended: String,
    pub performance_benefit: String,
    pub risks: String,
    pub reversibility: String,
    pub evidence: String,
    pub item_count: String,
}

#[derive(Clone, Debug, Default)]
pub struct CleanupPlanDataset {
    pub total_recoverable_gb: f64,
    pub safe_gb: f64,
    pub moderate_gb: f64,
    pub advanced_gb: f64,
    pub actions: Vec<CleanupPlanActionItem>,
}

#[derive(Clone, Debug)]
pub struct AuditHistoryEntry {
    pub snapshot_id: String,
    pub timestamp: String,
    pub overall_score: f64,
    pub total_used_gb: f64,
    pub total_free_gb: f64,
    pub estimated_recoverable_gb: f64,
    pub files_inspected: u64,
}

#[derive(Clone, Debug)]
pub struct ClassificationItem {
    pub classification: String,
    pub title: String,
    pub category: String,
    pub severity: String,
    pub recoverable_gb: f64,
    pub recommendation: String,
    pub evidence: String,
    pub timeline: String,
}

#[derive(Clone, Debug)]
pub struct RecyclePreview {
    pub source_label: String,
    pub stored_plan: StoredPlan,
    pub allowed_count: usize,
    pub blocked_count: usize,
    pub total_bytes: u64,
    pub preview_paths: Vec<String>,
    pub blocked_reasons: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RecycleLogEntry {
    pub target: String,
    pub ok: bool,
    pub message: String,
    pub freed_mb: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct RecycleExecutionOutcome {
    pub succeeded_paths: Vec<String>,
    pub succeeded_count: u64,
    pub failed_count: u64,
    pub estimated_mb: f64,
    pub measured_freed_mb: f64,
    pub logs: Vec<RecycleLogEntry>,
    pub summary_message: String,
    pub sync_warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiPrefs {
    #[serde(default = "default_lang_code")]
    pub lang: String,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default)]
    pub advanced_mode: bool,
    #[serde(default)]
    pub favorites: Vec<String>,
}

fn default_lang_code() -> String {
    "en".to_string()
}

fn default_theme_mode() -> String {
    "system".to_string()
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            lang: default_lang_code(),
            theme_mode: default_theme_mode(),
            advanced_mode: false,
            favorites: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LivePathChild {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified: Option<String>,
}

#[derive(Clone, Debug)]
pub struct LivePathInspection {
    pub path: String,
    pub parent_path: Option<String>,
    pub exists: bool,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub direct_item_count: usize,
    pub modified: Option<String>,
    pub created: Option<String>,
    pub children: Vec<LivePathChild>,
    pub error: Option<String>,
}

/// Lightweight precomputed fallback rows stored behind an `Arc` on `AtlasSnapshot`
/// so rebuilding the search index off-thread never walks or clones snapshot collections on the UI thread (B11).
#[derive(Clone, Debug, Default)]
pub struct SearchIndexFallbackInputs {
    pub rows: Vec<atlas_scanner::search::SearchRow>,
}

#[derive(Clone, Debug)]
pub struct AtlasSnapshot {
    pub summary: SummarySnapshot,
    pub drives: Vec<DriveItem>,
    pub categories: Vec<CategoryItem>,
    pub hierarchy: Vec<StorageTreeNode>,
    pub special_buckets: Vec<SpecialBucketItem>,
    pub largest_dirs: Vec<FolderItem>,
    pub largest_files: Vec<LargeFileItem>,
    pub duplicate_groups: Vec<DuplicateGroupItem>,
    pub duplicate_folders: Vec<DuplicateFolderItem>,
    pub unnecessary: UnnecessaryFilesSummary,
    pub forgotten: ForgottenFilesDataset,
    pub applications: ApplicationsDataset,
    pub cleanup_plan: CleanupPlanDataset,
    pub audit_history: Vec<AuditHistoryEntry>,
    pub classification_items: Vec<ClassificationItem>,
    pub cleaners_cached: Option<AllCleanersReport>,
    pub history: HistoryResponse,
    pub settings: AtlasSettings,
    pub ui_prefs: UiPrefs,
    pub ai_config: AiConfig,
    pub server_connected: bool,
    pub search_fallback_inputs: std::sync::Arc<SearchIndexFallbackInputs>,
}

impl AtlasSnapshot {
    pub fn empty() -> Self {
        Self {
            summary: SummarySnapshot {
                generated_at: "Loading...".to_string(),
                machine_name: "Local Workstation".to_string(),
                machine_model: String::new(),
                os_caption: "Microsoft Windows".to_string(),
                ..SummarySnapshot::default()
            },
            drives: Vec::new(),
            categories: Vec::new(),
            hierarchy: Vec::new(),
            special_buckets: Vec::new(),
            largest_dirs: Vec::new(),
            largest_files: Vec::new(),
            duplicate_groups: Vec::new(),
            duplicate_folders: Vec::new(),
            unnecessary: UnnecessaryFilesSummary::default(),
            forgotten: ForgottenFilesDataset::default(),
            applications: ApplicationsDataset::default(),
            cleanup_plan: CleanupPlanDataset::default(),
            audit_history: Vec::new(),
            classification_items: Vec::new(),
            cleaners_cached: None,
            history: HistoryResponse {
                total_sessions: 0,
                returned_sessions: 0,
                last_restorable_session_id: None,
                last_restorable_item_count: 0,
                last_restorable_bytes: 0,
                sessions: Vec::new(),
            },
            settings: AtlasSettings::default(),
            ui_prefs: UiPrefs::default(),
            ai_config: AiConfig::default(),
            server_connected: false,
            search_fallback_inputs: std::sync::Arc::new(SearchIndexFallbackInputs::default()),
        }
    }
}
