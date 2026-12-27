#[test]
fn test_default_config_values() {
    let cfg = time_reminder::config::Config::default();
    assert_eq!(cfg.interval_minutes, 30);
    assert_eq!(cfg.display_duration_secs, 4);
    assert_eq!(cfg.time_format, "12h");
    assert_eq!(cfg.position, "top-center");
    assert!(!cfg.run_on_startup);
}

#[test]
fn test_config_serialization_roundtrip() {
    let cfg = time_reminder::config::Config {
        run_on_startup: true,
        ..Default::default()
    };
    let json = serde_json::to_string_pretty(&cfg).unwrap();
    let loaded: time_reminder::config::Config = serde_json::from_str(&json).unwrap();
    assert_eq!(cfg.interval_minutes, loaded.interval_minutes);
    assert_eq!(cfg.position, loaded.position);
    assert!(loaded.run_on_startup);
}

#[test]
fn test_run_on_startup_backward_compatibility() {
    // Legacy JSON without run_on_startup, ignored_processes, or custom_games
    let legacy_json = r#"{
        "interval_minutes": 15,
        "display_duration_secs": 4,
        "time_format": "24h",
        "position": "top-center",
        "hotkey": "Alt+T"
    }"#;
    let loaded: time_reminder::config::Config = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(loaded.interval_minutes, 15);
    assert!(!loaded.run_on_startup);
    assert!(loaded.ignored_processes.is_empty());
    assert!(loaded.custom_games.is_empty());
}

const TEST_RUN_KEY_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

struct TestRegValueGuard {
    subkey: &'static str,
    value_name: String,
}

impl Drop for TestRegValueGuard {
    fn drop(&mut self) {
        let _ = time_reminder::config::set_run_on_startup_at(
            self.subkey,
            &self.value_name,
            std::path::Path::new(""),
            false,
        );
    }
}

#[test]
fn test_run_on_startup_registry_functions() {
    use time_reminder::config::{check_run_on_startup_at, set_run_on_startup_at};

    let value_name = format!("TimeReminder_Test_{}", std::process::id());
    let _guard = TestRegValueGuard {
        subkey: TEST_RUN_KEY_SUBKEY,
        value_name: value_name.clone(),
    };
    let exe_path = std::env::current_exe().unwrap();

    // Ensure clean start for the isolated test value
    let _ = set_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name, &exe_path, false);
    assert!(!check_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name));

    // Verify enabling
    let res = set_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name, &exe_path, true);
    assert!(res.is_ok(), "set_run_on_startup_at(true) failed: {:?}", res);
    assert!(check_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name));

    // Verify disabling
    let res_disable = set_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name, &exe_path, false);
    assert!(
        res_disable.is_ok(),
        "set_run_on_startup_at(false) failed: {:?}",
        res_disable
    );
    assert!(!check_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name));
}

#[test]
fn test_set_run_on_startup_at_delete_nonexistent_returns_ok() {
    use time_reminder::config::{check_run_on_startup_at, set_run_on_startup_at};

    let value_name = format!("TimeReminder_Test_Missing_{}", std::process::id());
    let _guard = TestRegValueGuard {
        subkey: TEST_RUN_KEY_SUBKEY,
        value_name: value_name.clone(),
    };

    assert!(!check_run_on_startup_at(TEST_RUN_KEY_SUBKEY, &value_name));
    let res = set_run_on_startup_at(
        TEST_RUN_KEY_SUBKEY,
        &value_name,
        std::path::Path::new(""),
        false,
    );
    assert!(
        res.is_ok(),
        "Deleting a non-existent test value should return Ok(()): {:?}",
        res
    );
}

#[test]
fn test_load_config_fallback_when_missing() {
    let temp_path = std::env::temp_dir().join("test_nonexistent_time_reminder_config.json");
    let _ = std::fs::remove_file(&temp_path);
    let cfg = time_reminder::config::load_config(&temp_path);
    assert_eq!(cfg.interval_minutes, 30);
    assert!(temp_path.exists());
    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_parse_hotkey() {
    use time_reminder::config::parse_hotkey;
    // Default Alt+T
    let (mod_flags, vk) = parse_hotkey("Alt+T");
    assert_eq!(mod_flags, 0x0001); // MOD_ALT
    assert_eq!(vk, 0x54); // 'T'

    // Ctrl+Shift+G
    let (mod_flags, vk) = parse_hotkey("Ctrl+Shift+G");
    assert_eq!(mod_flags, 0x0002 | 0x0004); // MOD_CONTROL | MOD_SHIFT
    assert_eq!(vk, 0x47); // 'G'
}

#[test]
fn test_atomic_save_config() {
    let temp_path = std::env::temp_dir().join("test_atomic_config.json");
    let cfg = time_reminder::config::Config {
        interval_minutes: 45,
        ..Default::default()
    };
    let res = time_reminder::config::save_config(&temp_path, &cfg);
    assert!(res.is_ok());
    let loaded = time_reminder::config::load_config(&temp_path);
    assert_eq!(loaded.interval_minutes, 45);
    // Ensure no dangling .tmp file remains
    let tmp_path = temp_path.with_extension("tmp");
    assert!(!tmp_path.exists());
    let _ = std::fs::remove_file(&temp_path);
}

#[test]
fn test_save_config_ignores_stale_tmp_and_leaves_no_tmp_files() {
    struct DirCleanup(std::path::PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "time_reminder_stale_tmp_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = DirCleanup(dir.clone());

    let stale_tmp = dir.join("config.tmp");
    std::fs::write(&stale_tmp, b"stale sentinel").unwrap();

    let cfg_path = dir.join("config.json");
    let expected = time_reminder::config::Config {
        interval_minutes: 45,
        display_duration_secs: 7,
        time_format: "24h".to_string(),
        position: "top-left".to_string(),
        hotkey: "Ctrl+Alt+R".to_string(),
        run_on_startup: true,
        ignored_processes: vec!["vlc.exe".to_string()],
        custom_games: vec!["balatro.exe".to_string()],
    };

    let res = time_reminder::config::save_config(&cfg_path, &expected);
    assert!(res.is_ok(), "save_config failed: {:?}", res);

    // Pre-existing config.tmp was never touched or overwritten.
    assert_eq!(std::fs::read(&stale_tmp).unwrap(), b"stale sentinel");

    // Zero new *.tmp files remain beside config.json.
    let tmp_files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert_eq!(tmp_files, vec!["config.tmp".to_string()]);

    let loaded = time_reminder::config::load_config(&cfg_path);
    assert_eq!(loaded, expected);
}

#[test]
fn test_load_config_with_utf8_bom() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_bom_time_reminder_config_{}.json",
        std::process::id()
    ));
    let bak_path = std::path::PathBuf::from(format!("{}.bak", temp_path.display()));
    let _ = std::fs::remove_file(&temp_path);
    let _ = std::fs::remove_file(&bak_path);

    let expected = time_reminder::config::Config {
        interval_minutes: 45,
        display_duration_secs: 6,
        time_format: "24h".to_string(),
        position: "top-left".to_string(),
        hotkey: "Ctrl+Shift+T".to_string(),
        run_on_startup: true,
        ignored_processes: vec!["vlc.exe".to_string()],
        custom_games: vec!["mygame.exe".to_string()],
    };
    let bom_json = format!("\u{FEFF}{}", serde_json::to_string_pretty(&expected).unwrap());
    std::fs::write(&temp_path, bom_json.as_bytes()).unwrap();

    let loaded = time_reminder::config::load_config(&temp_path);
    assert_eq!(loaded, expected);
    assert!(!bak_path.exists(), "BOM-prefixed valid config should not create .bak");

    let _ = std::fs::remove_file(&temp_path);
    let _ = std::fs::remove_file(&bak_path);
}

#[test]
fn test_load_config_malformed_json_backs_up_without_wiping() {
    let temp_path = std::env::temp_dir().join(format!(
        "test_malformed_time_reminder_config_{}.json",
        std::process::id()
    ));
    let bak_path = std::path::PathBuf::from(format!("{}.bak", temp_path.display()));
    let _ = std::fs::remove_file(&temp_path);
    let _ = std::fs::remove_file(&bak_path);

    let raw_bytes = b"{ \"interval_minutes\": 45, malformed }";
    std::fs::write(&temp_path, raw_bytes).unwrap();

    let loaded = time_reminder::config::load_config(&temp_path);
    assert_eq!(loaded, time_reminder::config::Config::default());
    assert_eq!(
        std::fs::read(&temp_path).unwrap(),
        raw_bytes,
        "Original malformed config.json must not be overwritten"
    );
    assert!(bak_path.exists(), "Expected backup file at <path>.bak");
    assert_eq!(
        std::fs::read(&bak_path).unwrap(),
        raw_bytes,
        "Backup file must preserve exact original bytes"
    );

    let _ = std::fs::remove_file(&temp_path);
    let _ = std::fs::remove_file(&bak_path);
}
