use atlas_scanner::ai_advisor::{
    build_metadata_preview, save_ai_config, AiConfig, AiConfigUpdate, LlmProvider, MetadataPreview,
};
use atlas_scanner::settings::{ignore_duplicate_group, save_settings, AtlasSettings};
use std::path::Path;

pub fn persist_settings(data_dir: &Path, settings: AtlasSettings) -> Result<AtlasSettings, String> {
    save_settings(data_dir, &settings)
}

pub fn ignore_dup_group(data_dir: &Path, hash: &str) -> Result<AtlasSettings, String> {
    ignore_duplicate_group(data_dir, hash)
}

pub fn toggle_ai_advisor(
    data_dir: &Path,
    enabled: bool,
    provider: LlmProvider,
) -> Result<AiConfig, String> {
    let update = AiConfigUpdate {
        enabled,
        provider,
        endpoint: None,
        model: None,
        api_key: None,
    };
    save_ai_config(data_dir, &update)
}

pub fn generate_ai_metadata_preview(paths: &[String]) -> MetadataPreview {
    build_metadata_preview(
        paths,
        Some("Explain these largest folders and recommend safe dry-run cleanup steps."),
    )
}
