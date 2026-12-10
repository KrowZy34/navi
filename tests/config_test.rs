use navi::config::{ConfigError, LlmProvider, NaviConfig, SttBackend};
use std::path::{Path, PathBuf};

#[test]
fn test_config_example_toml_parses_and_validates() {
    let example_path = Path::new("config.example.toml");
    assert!(
        example_path.exists(),
        "config.example.toml must exist at repository root"
    );

    let raw = std::fs::read_to_string(example_path).expect("failed to read config.example.toml");
    let fake_home = Path::new("/home/tester");
    let cfg = NaviConfig::from_toml_str(&raw, example_path, Some(fake_home))
        .expect("config.example.toml must deserialize and validate without errors");

    assert_eq!(cfg.daemon.log_level, "info");
    assert_eq!(cfg.audio.sample_rate_hz, 16_000);
    assert_eq!(cfg.audio.ring_buffer_secs, 2);
    assert!(cfg.wakeword.enabled);
    assert_eq!(cfg.wakeword.phrase, "Oye Navi");
    assert_eq!(cfg.stt.backend, SttBackend::WhisperCli);
    assert_eq!(cfg.llm.provider, LlmProvider::Ollama);
    assert_eq!(cfg.llm.model, "qwen2.5:3b");
    assert_eq!(cfg.llm.vision_model.as_deref(), Some("qwen3-vl:2b"));
    assert!(cfg.llm.prewarm_on_listening);
    assert_eq!(
        cfg.memory.vault_path,
        PathBuf::from("/home/tester/NaviVault")
    );
    assert_eq!(
        cfg.memory.sqlite_path,
        PathBuf::from("/home/tester/.local/share/navi/memory.db")
    );
    assert_eq!(
        cfg.tts.piper_bin,
        PathBuf::from("/home/tester/.local/bin/piper")
    );
}

#[test]
fn test_load_from_disk_file_and_missing_file_error() {
    let tmp_dir = std::env::temp_dir().join(format!("navi_cfg_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let cfg_path = tmp_dir.join("config.toml");

    let custom_toml = r#"
[daemon]
log_level = "debug"

[llm]
model = "qwen2.5:3b"
num_ctx = 4096

[llm.cloud_fallback]
enabled = true
base_url = "https://example.com/v1"
model = "gemini-2.5-flash"
api_key_env = "NAVI_CLOUD_API_KEY"
"#;
    std::fs::write(&cfg_path, custom_toml).unwrap();

    let loaded = NaviConfig::load_from_path(&cfg_path).expect("should load temp config.toml");
    assert_eq!(loaded.daemon.log_level, "debug");
    let cloud = loaded
        .llm
        .cloud_fallback
        .expect("cloud_fallback must be populated");
    assert!(cloud.enabled);
    assert_eq!(cloud.api_key_env, "NAVI_CLOUD_API_KEY");

    // Missing file returns ConfigError::Io
    let missing = tmp_dir.join("does_not_exist.toml");
    let err = NaviConfig::load_from_path(&missing).unwrap_err();
    assert!(matches!(err, ConfigError::Io { .. }));

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
