//! #99: Property-based security fuzzing suites (6 × 1,000 cases, 0 panics).
use atlas_scanner::action::{
    extract_age_days_threshold, extract_extension_filters, extract_size_threshold_bytes,
    prompt_wants_mutation,
};
use atlas_scanner::cleaners::hygiene::{parse_lnk_target_bytes, parse_url_local_target};
use atlas_scanner::cleaners::rules_engine::{parse_rule_pack, validate_rule_pack};
use atlas_scanner::mft::{parse_usn_records_v2, reconstruct_paths, MftRawRecord};
use atlas_scanner::safety::{check_path_syntactic, normalize_path_lower};
use atlas_scanner::startup::parse_uninstall_command;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn prompt_parser_never_panics_and_negation_blocks_mutation(
        raw in "\\PC{0,160}",
        neg in prop_oneof![
            Just("do not delete"),
            Just("don't delete"),
            Just("keep"),
            Just("never remove"),
            Just("without cleaning"),
            Just("لا تحذف"),
        ],
    ) {
        let _ = prompt_wants_mutation(&raw);
        let _ = extract_size_threshold_bytes(&raw);
        let _ = extract_age_days_threshold(&raw);
        let _ = extract_extension_filters(&raw);

        let negated = format!("{neg} {raw}");
        prop_assert!(
            !prompt_wants_mutation(&negated),
            "negated prompt classified as mutation: {negated:?}"
        );
    }

    #[test]
    fn hygiene_shortcut_parsers_never_panic(
        lnk in prop::collection::vec(any::<u8>(), 0..512),
        url in "\\PC{0,512}",
    ) {
        let _ = parse_lnk_target_bytes(&lnk, None);
        let _ = parse_url_local_target(&url);
    }

    #[test]
    fn startup_uninstall_command_parser_never_panics(raw in "\\PC{0,256}") {
        let _ = parse_uninstall_command(&raw);
    }

    #[test]
    fn rules_engine_parser_and_validator_never_panic(raw in "\\PC{0,512}") {
        if let Ok(pack) = parse_rule_pack(&raw) {
            let _ = validate_rule_pack(&pack);
        }
    }

    #[test]
    fn safety_syntactic_checks_never_panic_and_block_protected_roots(
        raw in "\\PC{0,256}",
        drive in b'A'..=b'Z',
        tail in "[a-zA-Z0-9_-]{1,32}",
    ) {
        let _ = normalize_path_lower(&raw);
        let _ = check_path_syntactic(&raw);

        let drive_root = format!("{}:\\", drive as char);
        prop_assert!(
            check_path_syntactic(&drive_root).is_some(),
            "drive root must be blocked: {drive_root}"
        );

        let windows_path = format!(r"C:\Windows\{tail}");
        prop_assert!(
            check_path_syntactic(&windows_path).is_some(),
            "Windows system path must be blocked: {windows_path}"
        );

        let rvt_path = format!(r"C:\Projects\{tail}.rvt");
        prop_assert!(
            check_path_syntactic(&rvt_path).is_some(),
            "Revit master .rvt file must be blocked: {rvt_path}"
        );
    }

    #[test]
    fn mft_usn_parser_and_path_reconstructor_never_panic(
        buf in prop::collection::vec(any::<u8>(), 0..512),
        start_offset in 0usize..64,
        nodes in prop::collection::vec(
            (0u64..16, 0u64..16, "[a-zA-Z0-9_.]{0,12}", any::<u32>(), any::<bool>()),
            0..32
        ),
    ) {
        let _ = parse_usn_records_v2(&buf, start_offset);
        let records: Vec<MftRawRecord> = nodes
            .into_iter()
            .map(|(frn, parent_frn, name, attributes, is_dir)| MftRawRecord {
                frn,
                parent_frn,
                name,
                attributes,
                is_dir,
            })
            .collect();
        let _ = reconstruct_paths(r"C:\", &records);
    }
}

#[test]
fn git_metadata_directory_is_always_blocked_by_safety_check() {
    let tmp = std::env::temp_dir().join(format!("atlas_proptest_git_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join(".git")).unwrap();
    let res = atlas_scanner::safety::check_deletable(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(res.is_err(), "directory containing .git must be blocked");
}
