use atlas_scanner::action::StoredPlan;
use atlas_scanner::ai_advisor::AiConfig;
use atlas_scanner::journal::HistoryResponse;
use atlas_scanner::settings::AtlasSettings;

#[derive(Clone, Debug, Default)]
pub struct SummarySnapshot {
    pub generated_at: String,
    pub machine_name: String,
    pub machine_model: String,
    pub os_caption: String,
    pub overall_score: f64,
    pub drives_scanned: u64,
    pub files_inspected: u64,
    pub total_capacity_gb: f64,
    pub total_used_gb: f64,
    pub total_free_gb: f64,
    pub estimated_recoverable_gb: f64,
    pub low_risk_recoverable_gb: f64,
    pub verified_duplicate_groups: u64,
    pub verified_duplicate_files: u64,
    pub critical_issues_total: u64,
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
    #[allow(dead_code)]
    pub bytes: u64,
    pub mb: f64,
    pub category: String,
}

#[derive(Clone, Debug)]
pub struct DuplicateFileEntry {
    pub name: String,
    pub path: String,
    pub is_recommended_keep: bool,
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
pub struct RecycleExecutionOutcome {
    pub succeeded_paths: Vec<String>,
    pub summary_message: String,
    pub sync_warning: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AtlasSnapshot {
    pub summary: SummarySnapshot,
    pub drives: Vec<DriveItem>,
    pub categories: Vec<CategoryItem>,
    pub largest_dirs: Vec<FolderItem>,
    pub largest_files: Vec<LargeFileItem>,
    pub duplicate_groups: Vec<DuplicateGroupItem>,
    pub history: HistoryResponse,
    pub settings: AtlasSettings,
    pub ai_config: AiConfig,
    pub server_connected: bool,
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
            largest_dirs: Vec::new(),
            largest_files: Vec::new(),
            duplicate_groups: Vec::new(),
            history: HistoryResponse {
                total_sessions: 0,
                returned_sessions: 0,
                last_restorable_session_id: None,
                last_restorable_item_count: 0,
                last_restorable_bytes: 0,
                sessions: Vec::new(),
            },
            settings: AtlasSettings::default(),
            ai_config: AiConfig::default(),
            server_connected: false,
        }
    }
}
