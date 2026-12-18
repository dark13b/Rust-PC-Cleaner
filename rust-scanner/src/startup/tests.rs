use super::approved::classify_impact;
use super::*;
use crate::safety::SafetyContext;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(label: &str) -> PathBuf {
    let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = env::temp_dir().join(format!("atlas_ws9_{}_{}_{}", label, std::process::id(), n));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn test_startup_approved_encode_decode_enabled_and_disabled() {
    // Enabled: 12 bytes starting with 0x02, remaining zero
    let enabled_bytes = encode_startup_approved(true, None);
    assert_eq!(enabled_bytes.len(), 12);
    assert_eq!(enabled_bytes[0], 0x02);
    assert_eq!(&enabled_bytes[1..], &[0u8; 11]);

    let decoded_en = decode_startup_approved(&enabled_bytes);
    assert!(decoded_en.enabled);
    assert_eq!(decoded_en.raw_flag, 0x02);
    assert_eq!(decoded_en.disabled_at_unix_secs, None);

    // Disabled: 12 bytes starting with 0x03 + 8-byte Windows FILETIME
    // 2026-01-01T00:00:00Z -> unix 1767225600
    let unix_ts: u64 = 1_767_225_600;
    let ft = (unix_ts + WINDOWS_TO_UNIX_EPOCH_SECS) * 10_000_000;
    let disabled_bytes = encode_startup_approved(false, Some(ft));
    assert_eq!(disabled_bytes.len(), 12);
    assert_eq!(disabled_bytes[0], 0x03);
    assert_eq!(&disabled_bytes[1..4], &[0u8; 3]);

    let decoded_dis = decode_startup_approved(&disabled_bytes);
    assert!(!decoded_dis.enabled);
    assert_eq!(decoded_dis.raw_flag, 0x03);
    assert_eq!(decoded_dis.disabled_at_unix_secs, Some(unix_ts));

    // Windows also uses 0x06 (enabled) and 0x07 (disabled)
    assert!(decode_startup_approved(&[0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).enabled);
    assert!(!decode_startup_approved(&[0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).enabled);

    // Empty slice defaults to enabled
    assert!(decode_startup_approved(&[]).enabled);
}

#[test]
fn test_parse_startup_journal_path() {
    assert_eq!(
        parse_startup_journal_path(r"HKCU\Run\Discord"),
        Some((StartupScope::Hkcu, "Discord".to_string()))
    );
    assert_eq!(
        parse_startup_journal_path(r"HKLM\Run\My App\Nested"),
        Some((StartupScope::Hklm, r"My App\Nested".to_string()))
    );
    assert_eq!(parse_startup_journal_path(r"HKCU\Other\Foo"), None);
    assert_eq!(parse_startup_journal_path(r"INVALID\Run\Foo"), None);
}

#[test]
fn test_parse_boot_duration_and_startup_impact_xml() {
    let sample_event_100 = r#"<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'>
      <System>
        <EventID>100</EventID>
        <TimeCreated SystemTime='2026-04-10T08:15:30.1234567Z'/>
      </System>
      <EventData>
        <Data Name='MainPathBootTime'>14200</Data>
        <Data Name='BootPostBootTime'>9800</Data>
        <Data Name='BootTime'>24000</Data>
      </EventData>
    </Event>"#;

    let info = parse_boot_duration_xml(sample_event_100).expect("parse Event 100");
    assert!(info.available);
    assert_eq!(info.boot_time_ms, Some(24000));
    assert_eq!(info.main_path_boot_time_ms, Some(14200));
    assert_eq!(info.post_boot_time_ms, Some(9800));
    assert_eq!(
        info.recorded_at.as_deref(),
        Some("2026-04-10T08:15:30.1234567Z")
    );

    let sample_event_101 = r#"<Event>
      <EventData>
        <Data Name='Name'>C:\Program Files\HeavyApp\heavy.exe</Data>
        <Data Name='TotalTime'>1850</Data>
      </EventData>
    </Event>
    <Event>
      <EventData>
        <Data Name="FileName">quick.exe</Data>
        <Data Name="TotalTime">180</Data>
      </EventData>
    </Event>"#;

    let impacts = parse_startup_degradation_xml(sample_event_101);
    assert_eq!(impacts.get("heavy.exe"), Some(&1850));
    assert_eq!(impacts.get("quick.exe"), Some(&180));
    assert_eq!(classify_impact(impacts.get("heavy.exe").copied()), "high");
    assert_eq!(classify_impact(impacts.get("quick.exe").copied()), "low");
    assert_eq!(classify_impact(None), "not_measured");
}

#[test]
fn test_parse_uninstall_command_strips_silent_flags() {
    let (exe, args, stripped) = parse_uninstall_command(
        r#""C:\Program Files\AcmeWidget\unins000.exe" /VERYSILENT /NORESTART /SP-"#,
    )
    .expect("parse quoted uninstall command");
    assert_eq!(exe, r"C:\Program Files\AcmeWidget\unins000.exe");
    assert!(args.is_empty());
    assert_eq!(stripped, vec!["/VERYSILENT", "/NORESTART", "/SP-"]);

    let (msi_exe, msi_args, msi_stripped) = parse_uninstall_command(
        r#"MsiExec.exe /X{1234-5678} /qn /qb- /passive PROP="hello world" /v"/qn""#,
    )
    .expect("parse msiexec");
    assert_eq!(msi_exe, "MsiExec.exe");
    assert_eq!(msi_args, vec!["/X{1234-5678}", r#"PROP="hello world""#]);
    assert_eq!(msi_stripped, vec!["/qn", "/qb-", "/passive", r#"/v"/qn""#]);

    // SYS-01: shell interpreters must be rejected, and msiexec resolves to System32
    assert!(validate_and_resolve_uninstall_exe("cmd.exe").is_err());
    assert!(validate_and_resolve_uninstall_exe("powershell.exe").is_err());
    assert!(validate_and_resolve_uninstall_exe(r"C:\Windows\System32\mshta.exe").is_err());
    assert!(validate_and_resolve_uninstall_exe(r"C:\Temp\evil.bat").is_err());
    let resolved_msi = validate_and_resolve_uninstall_exe("MsiExec.exe").expect("resolve msiexec");
    assert!(resolved_msi
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(r"\system32\msiexec.exe"));

    assert!(parse_uninstall_command("   ").is_err());
}

#[test]
fn test_validate_uninstall_subkey_blocks_traversal() {
    assert!(validate_uninstall_subkey("MyApp_is1").is_ok());
    assert!(validate_uninstall_subkey("{1234-5678}").is_ok());
    assert!(validate_uninstall_subkey("").is_err());
    assert!(validate_uninstall_subkey("..").is_err());
    assert!(validate_uninstall_subkey(r"Foo\Bar").is_err());
    assert!(validate_uninstall_subkey("Foo/Bar").is_err());
}

#[test]
fn test_leftover_scanner_on_temp_dirs_respects_check_deletable() {
    let base = make_temp_dir("leftover_scan");
    let appdata = base.join("AppData_Roaming");
    let localappdata = base.join("AppData_Local");
    let programdata = base.join("ProgramData");
    fs::create_dir_all(&appdata).unwrap();
    fs::create_dir_all(&localappdata).unwrap();
    fs::create_dir_all(&programdata).unwrap();

    // 1. Cleanable leftover folder directly matching app name
    let cleanable_dir = appdata.join("AcmeWidget");
    fs::create_dir_all(&cleanable_dir).unwrap();
    fs::write(cleanable_dir.join("settings.json"), b"{\"theme\":\"dark\"}").unwrap();

    // 2. Publisher/App nested folder containing a protected .rvt master -> MUST be blocked by check_deletable!
    let protected_dir = localappdata.join("AcmeCorp").join("AcmeWidget");
    fs::create_dir_all(&protected_dir).unwrap();
    fs::write(protected_dir.join("building_master.rvt"), b"revit-data").unwrap();

    // 3. Unrelated folder that must NOT match
    let unrelated_dir = programdata.join("TotallyDifferentTool");
    fs::create_dir_all(&unrelated_dir).unwrap();
    fs::write(unrelated_dir.join("data.bin"), b"keep-me").unwrap();

    let roots = vec![
        ("%APPDATA%", appdata.clone()),
        ("%LOCALAPPDATA%", localappdata.clone()),
        ("%ProgramData%", programdata.clone()),
    ];

    let ctx = SafetyContext {
        data_dir: Some(base.join("atlas_data")),
        settings_dir: Some(base.join("atlas_data")),
        ..Default::default()
    };

    let results = scan_leftover_dirs_in_roots("AcmeWidget", Some("AcmeCorp"), &roots, &ctx);
    assert_eq!(
        results.len(),
        2,
        "Expected 2 matching leftovers, got {:?}",
        results
    );

    let cleanable = results
        .iter()
        .find(|r| r.root_label == "%APPDATA%")
        .expect("cleanable leftover in APPDATA");
    assert!(
        cleanable.deletable,
        "Expected APPDATA leftover to be deletable"
    );
    assert!(cleanable.block_reason.is_none());
    assert_eq!(cleanable.risk, "moderate");
    assert!(cleanable.size_bytes > 0);

    let blocked = results
        .iter()
        .find(|r| r.root_label == "%LOCALAPPDATA%")
        .expect("protected leftover in LOCALAPPDATA");
    assert!(
        !blocked.deletable,
        "Expected folder with .rvt to be blocked"
    );
    assert!(blocked.block_reason.is_some());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_format_reg_backup_escaping_and_types() {
    let key_path =
        r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\AcmeWidget";
    let values = vec![
        (
            "".to_string(),
            RegBackupValue::Sz("Default Value".to_string()),
        ),
        (
            "DisplayName".to_string(),
            RegBackupValue::Sz("Acme \"Pro\" Widget".to_string()),
        ),
        (
            "InstallLocation".to_string(),
            RegBackupValue::Sz(r"C:\Program Files\Acme\Widget".to_string()),
        ),
        (
            "EstimatedSize".to_string(),
            RegBackupValue::Dword(0x00001a2b),
        ),
        (
            "ExpandPath".to_string(),
            RegBackupValue::ExpandSz("%APPDATA%".to_string()),
        ),
        (
            "RawFlags".to_string(),
            RegBackupValue::Binary(vec![0x02, 0x00, 0xff]),
        ),
    ];

    let reg_text = format_reg_backup(key_path, &values);
    assert!(reg_text.starts_with("Windows Registry Editor Version 5.00\r\n\r\n"));
    assert!(reg_text.contains(&format!("[{}]\r\n", key_path)));
    assert!(reg_text.contains("@=\"Default Value\"\r\n"));
    assert!(reg_text.contains("\"DisplayName\"=\"Acme \\\"Pro\\\" Widget\"\r\n"));
    assert!(reg_text.contains("\"InstallLocation\"=\"C:\\\\Program Files\\\\Acme\\\\Widget\"\r\n"));
    assert!(reg_text.contains("\"EstimatedSize\"=dword:00001a2b\r\n"));
    assert!(reg_text.contains("\"ExpandPath\"=hex(2):"));
    assert!(reg_text.contains("\"RawFlags\"=hex:02,00,ff\r\n"));
}

#[test]
fn parse_logon_scheduled_tasks_flags_protected_microsoft_tasks() {
    let csv = concat!(
        "\"HostName\",\"TaskName\",\"Status\",\"Scheduled Task State\",\"Schedule Type\",\"Task To Run\"\r\n",
        "\"PC\",\"\\Microsoft\\Windows\\Defender\\Scan\",\"Ready\",\"Enabled\",\"At logon only\",\"C:\\Windows\\System32\\MpCmdRun.exe\"\r\n",
        "\"PC\",\"\\ThirdParty\\Updater\",\"Ready\",\"Enabled\",\"At logon only\",\"C:\\Apps\\updater.exe\"\r\n",
        "\"PC\",\"\\ThirdParty\\DailyJob\",\"Ready\",\"Enabled\",\"Daily\",\"C:\\Apps\\daily.exe\"\r\n",
        "\"PC\",\"\\ThirdParty\\DisabledLogon\",\"Disabled\",\"Disabled\",\"At logon only\",\"C:\\Apps\\off.exe\"\r\n",
    );
    let items = parse_logon_scheduled_tasks_csv(csv, &HashMap::new());
    assert_eq!(items.len(), 3);
    let ms = items
        .iter()
        .find(|e| e.name.contains("Defender"))
        .expect("MS task");
    assert!(ms.protected);
    assert_eq!(ms.source, "scheduled_task");
    let third = items
        .iter()
        .find(|e| e.name.contains("Updater"))
        .expect("3p task");
    assert!(!third.protected);
    assert!(third.enabled);
    let off = items
        .iter()
        .find(|e| e.name.contains("DisabledLogon"))
        .expect("disabled task");
    assert!(!off.enabled);
}

#[test]
fn startup_folder_listing_and_journal_path_roundtrip() {
    let dir = env::temp_dir().join(format!("atlas_startup_folder_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("desktop.ini"), "[LocalizedFileNames]").unwrap();
    fs::write(dir.join("MyApp.lnk"), "shortcut").unwrap();

    let entries =
        list_startup_folder_entries_in(&dir, StartupScope::StartupFolderUser, &HashMap::new());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "MyApp.lnk");
    assert_eq!(entries[0].source, "startup_folder");
    assert_eq!(entries[0].scope, "STARTUP_USER");

    assert_eq!(
        parse_startup_journal_path(r"STARTUP_USER\StartupFolder\MyApp.lnk"),
        Some((StartupScope::StartupFolderUser, "MyApp.lnk".to_string()))
    );
    assert_eq!(
        parse_startup_journal_path(r"SCHEDULED_TASK\Task\\ThirdParty\Updater"),
        Some((
            StartupScope::ScheduledTask,
            r"\ThirdParty\Updater".to_string()
        ))
    );

    // Protected OS task cannot be disabled (with or without leading backslash — SYS-05)
    let err = toggle_startup_entry(
        &dir,
        "SCHEDULED_TASK",
        r"\Microsoft\Windows\Defender\Scan",
        false,
    )
    .unwrap_err();
    assert!(err.contains("protected"));

    let err_no_slash = toggle_startup_entry(
        &dir,
        "SCHEDULED_TASK",
        r"Microsoft\Windows\WindowsUpdate\Scheduled Start",
        false,
    )
    .unwrap_err();
    assert!(err_no_slash.contains("protected"));
    assert!(
        is_protected_startup_item(r"Microsoft\Windows\WindowsUpdate\Scheduled Start", ""),
        "Unprefixed Microsoft\\Windows\\ task must be protected purely by normalized name"
    );
    assert!(is_protected_startup_item(
        "MyCustomName",
        r"C:\Windows\System32\SecurityHealthSystray.exe"
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn leftover_scanner_never_flags_vendor_parent_folders_sys02() {
    let base = make_temp_dir("leftover_sys02");
    let appdata = base.join("AppData_Roaming");
    fs::create_dir_all(appdata.join("Mozilla").join("Firefox")).unwrap();
    fs::write(
        appdata.join("Mozilla").join("Firefox").join("profiles.ini"),
        b"firefox",
    )
    .unwrap();
    fs::create_dir_all(appdata.join("JetBrains").join("IntelliJ2025")).unwrap();
    fs::write(
        appdata
            .join("JetBrains")
            .join("IntelliJ2025")
            .join("options.xml"),
        b"idea",
    )
    .unwrap();
    fs::create_dir_all(appdata.join("VisualVM")).unwrap();
    fs::write(appdata.join("VisualVM").join("config.bin"), b"vvm").unwrap();
    fs::create_dir_all(appdata.join("AcmeVendor").join("OtherProduct")).unwrap();
    fs::write(
        appdata
            .join("AcmeVendor")
            .join("OtherProduct")
            .join("data.bin"),
        b"keep",
    )
    .unwrap();

    let roots = vec![("%APPDATA%", appdata.clone())];
    let ctx = SafetyContext {
        data_dir: Some(base.join("atlas_data")),
        settings_dir: Some(base.join("atlas_data")),
        ..Default::default()
    };

    // Uninstalling "Mozilla Thunderbird" must NEVER flag `%APPDATA%\Mozilla` (with or without publisher)!
    let moz = scan_leftover_dirs_in_roots("Mozilla Thunderbird", Some("Mozilla"), &roots, &ctx);
    assert!(
        !moz.iter().any(|r| r.path.ends_with(r"\Mozilla")),
        "Must never flag entire Mozilla vendor folder: {:?}",
        moz
    );
    let moz_no_pub = scan_leftover_dirs_in_roots("Mozilla Thunderbird", None, &roots, &ctx);
    assert!(
        !moz_no_pub.iter().any(|r| r.path.ends_with(r"\Mozilla")),
        "Must never reverse-containment match vendor folder without publisher: {:?}",
        moz_no_pub
    );
    let acme_no_pub = scan_leftover_dirs_in_roots("AcmeVendor Widget", None, &roots, &ctx);
    assert!(
        !acme_no_pub.iter().any(|r| r.path.ends_with(r"\AcmeVendor")),
        "Must never reverse-containment match arbitrary vendor parent folder: {:?}",
        acme_no_pub
    );

    // Uninstalling "JetBrains PyCharm 2024.1" must NEVER flag `%APPDATA%\JetBrains`!
    let jb =
        scan_leftover_dirs_in_roots("JetBrains PyCharm 2024.1", Some("JetBrains"), &roots, &ctx);
    assert!(
        !jb.iter().any(|r| r.path.ends_with(r"\JetBrains")),
        "Must never flag entire JetBrains vendor folder: {:?}",
        jb
    );

    // Uninstalling "Microsoft Visual Studio 2022" must NOT single-token match unrelated "VisualVM"
    let vs = scan_leftover_dirs_in_roots(
        "Microsoft Visual Studio 2022",
        Some("Microsoft"),
        &roots,
        &ctx,
    );
    assert!(
        vs.is_empty(),
        "Multi-word app name must not reduce to single generic token: {:?}",
        vs
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn parse_logon_scheduled_tasks_xml_is_locale_independent_sys16() {
    let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Tasks>
  <Task>
    <RegistrationInfo><URI>\Microsoft\Windows\Defender\Scan</URI></RegistrationInfo>
    <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
    <Settings><Enabled>true</Enabled></Settings>
    <Actions><Exec><Command>C:\Windows\System32\MpCmdRun.exe</Command></Exec></Actions>
  </Task>
  <Task>
    <RegistrationInfo><URI>\Vendor\Helper</URI></RegistrationInfo>
    <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
    <Settings><Enabled>false</Enabled></Settings>
    <Actions><Exec><Command>C:\Apps\helper.exe</Command><Arguments>--tray</Arguments></Exec></Actions>
  </Task>
  <Task>
    <RegistrationInfo><URI>\Vendor\DailyBackup</URI></RegistrationInfo>
    <Triggers><CalendarTrigger><Enabled>true</Enabled></CalendarTrigger></Triggers>
    <Settings><Enabled>true</Enabled></Settings>
    <Actions><Exec><Command>C:\Apps\backup.exe</Command></Exec></Actions>
  </Task>
</Tasks>"#;
    let items = parse_logon_scheduled_tasks_xml(xml, &HashMap::new());
    assert_eq!(items.len(), 2);
    assert!(items
        .iter()
        .any(|i| i.name.contains("Defender") && i.protected && i.enabled));
    assert!(items
        .iter()
        .any(|i| i.name == r"\Vendor\Helper" && !i.protected && !i.enabled));
}

#[test]
fn quote_win32_arg_prevents_argument_smuggling_hr06() {
    use super::uninstaller::quote_win32_arg;

    // Legitimate balanced embedded-quote MSI property is preserved verbatim
    assert_eq!(
        quote_win32_arg(r#"PROP="hello world""#),
        r#"PROP="hello world""#
    );

    // Unquoted whitespace after closing quote MUST be quoted as a single argv token (no `/qn` smuggling)
    assert_eq!(quote_win32_arg(r#"PROP="x" /qn"#), r#""PROP=\"x\" /qn""#);

    // Unbalanced quotes MUST be escaped and wrapped
    assert_eq!(quote_win32_arg(r#"PROP="unclosed"#), r#""PROP=\"unclosed""#);

    // Escaped quote before whitespace MUST NOT leave `/qn` unquoted
    assert_eq!(
        quote_win32_arg(r#"PROP="foo\" /qn"#),
        r#""PROP=\"foo\\\" /qn""#
    );
}

#[test]
fn scheduled_task_toggle_fails_closed_when_xml_missing_and_parses_localized_csv() {
    use super::entries::validate_scheduled_task_toggle;

    // Fail-closed when disabling and XML could not be queried
    let missing_err = validate_scheduled_task_toggle(r"\Vendor\Updater", false, None).unwrap_err();
    assert!(missing_err.contains("fail-closed"));

    // Enabling does not block on missing XML
    assert!(validate_scheduled_task_toggle(r"\Vendor\Updater", true, None).is_ok());

    // Non-logon task blocked when disabling
    let non_logon_xml = r#"<Task><Triggers><CalendarTrigger/></Triggers><Actions><Exec><Command>C:\Apps\u.exe</Command></Exec></Actions></Task>"#;
    assert!(validate_scheduled_task_toggle(r"\Vendor\Daily", false, Some(non_logon_xml)).is_err());

    // Valid third-party logon task allowed
    let ok_xml = r#"<Task><Triggers><LogonTrigger/></Triggers><Actions><Exec><Command>C:\Apps\u.exe</Command></Exec></Actions></Task>"#;
    assert!(validate_scheduled_task_toggle(r"\Vendor\Updater", false, Some(ok_xml)).is_ok());

    // Non-English (German) schtasks /Query /FO CSV /V output parsed via positional columns
    let german_csv = concat!(
        "\"Hostname\",\"Aufgabenname\",\"Nächste Laufzeit\",\"Status\",\"Anmeldemodus\",\"Letzte Laufzeit\",\"Letztes Ergebnis\",\"Autor\",\"Auszuführende Aufgabe\",\"Starten in\",\"Kommentar\",\"Status der geplanten Aufgabe\",\"Leerlaufzeit\",\"Energieverwaltung\",\"Als Benutzer ausführen\",\"Aufgabe löschen\",\"Beenden\",\"Zeitplan\",\"Zeitplantyp\"\r\n",
        "\"PC\",\"\\Vendor\\Helper\",\"N/A\",\"Bereit\",\"Interaktiv\",\"N/A\",\"0\",\"Vendor\",\"C:\\Apps\\helper.exe\",\"\",\"\",\"Aktiviert\",\"\",\"\",\"User\",\"\",\"\",\"\",\"Bei Anmeldung\"\r\n",
        "\"PC\",\"\\Vendor\\OffHelper\",\"N/A\",\"Deaktiviert\",\"Interaktiv\",\"N/A\",\"0\",\"Vendor\",\"C:\\Apps\\off.exe\",\"\",\"\",\"Deaktiviert\",\"\",\"\",\"User\",\"\",\"\",\"\",\"Bei Anmeldung\"\r\n",
    );
    let items = parse_logon_scheduled_tasks_csv(german_csv, &HashMap::new());
    assert_eq!(
        items.len(),
        2,
        "Localized German CSV should parse 2 logon tasks: {:?}",
        items
    );
    assert!(items
        .iter()
        .any(|e| e.name == r"\Vendor\Helper" && e.enabled));
    assert!(items
        .iter()
        .any(|e| e.name == r"\Vendor\OffHelper" && !e.enabled));
}

#[test]
fn configure_uninstall_command_preserves_msi_embedded_quotes() {
    use super::uninstaller::configure_uninstall_command;

    let cmd = configure_uninstall_command(
        std::path::Path::new(r"C:\Windows\System32\msiexec.exe"),
        &[
            "/X{1234-5678}".to_string(),
            r#"PROP="hello world""#.to_string(),
        ],
    );
    let rendered: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().to_string())
        .collect();
    assert_eq!(rendered, vec!["/X{1234-5678}", r#"PROP="hello world""#]);
}

#[test]
fn scheduled_task_xml_unescapes_entities_guards_self_closing_and_checks_all_exec_actions() {
    use super::entries::validate_scheduled_task_toggle;

    // Multi-<Exec> task: 1st action is benign with self-closing <Arguments/>,
    // 2nd action invokes protected Windows Defender binary with XML entity quotes.
    let multi_exec_xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Tasks>
  <Task>
    <RegistrationInfo><URI>\Vendor\ChainedHelper</URI></RegistrationInfo>
    <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
    <Settings><Enabled>true</Enabled></Settings>
    <Actions>
      <Exec>
        <Command>C:\Apps\A &amp; B\helper.exe</Command>
        <Arguments/>
      </Exec>
      <Exec>
        <Command>&quot;C:\Program Files\Windows Defender\MpCmdRun.exe&quot;</Command>
        <Arguments>-Scan &amp; -SignatureUpdate</Arguments>
      </Exec>
    </Actions>
  </Task>
</Tasks>"#;

    let items = parse_logon_scheduled_tasks_xml(multi_exec_xml, &HashMap::new());
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].command, r"C:\Apps\A & B\helper.exe",
        "XML entities must be unescaped and self-closing <Arguments/> must not swallow subsequent XML"
    );
    assert!(
        items[0].protected,
        "Multi-<Exec> task whose second action runs a protected binary MUST be marked protected"
    );

    // Disabling must be blocked even though the first <Exec> is benign!
    let err = validate_scheduled_task_toggle(r"\Vendor\ChainedHelper", false, Some(multi_exec_xml))
        .expect_err(
            "Multi-<Exec> task with protected second action MUST be blocked from disabling",
        );
    assert!(err.contains("protected"), "unexpected error: {err}");

    // Benign multi-<Exec> task with XML entities & self-closing <Arguments/> is still allowed
    let benign_multi_xml = r#"<Task>
      <Triggers><LogonTrigger/></Triggers>
      <Actions>
        <Exec><Command>C:\Apps\Foo &amp; Bar\one.exe</Command><Arguments/></Exec>
        <Exec><Command>&apos;C:\Apps\two.exe&apos;</Command><Arguments>--tag=&lt;ok&gt;</Arguments></Exec>
      </Actions>
    </Task>"#;
    assert!(
        validate_scheduled_task_toggle(r"\Vendor\BenignMulti", false, Some(benign_multi_xml))
            .is_ok()
    );
}
