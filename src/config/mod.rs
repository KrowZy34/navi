use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const CONFIG_ENV_VAR: &str = "NAVI_CONFIG";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse TOML config '{path}': {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("invalid configuration: {0}")]
    Validation(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NaviConfig {
    pub daemon: DaemonConfig,
    pub audio: AudioConfig,
    pub wakeword: WakeWordConfig,
    pub vad: VadConfig,
    pub live_mode: LiveModeConfig,
    pub stt: SttConfig,
    pub llm: LlmConfig,
    pub tts: TtsConfig,
    pub desktop: DesktopConfig,
    pub policy: PolicyConfig,
    pub memory: MemoryConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DaemonConfig {
    pub socket_path: Option<PathBuf>,
    pub log_level: String,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_path: None,
            log_level: "info".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioConfig {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub sample_rate_hz: u32,
    pub ring_buffer_secs: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            sample_rate_hz: 16_000,
            ring_buffer_secs: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WakeWordConfig {
    pub enabled: bool,
    pub phrase: String,
    pub threshold: f32,
    pub melspectrogram_model: PathBuf,
    pub embedding_model: PathBuf,
    pub classifier_model: PathBuf,
}

impl Default for WakeWordConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            phrase: "Oye Navi".to_string(),
            threshold: 0.60,
            melspectrogram_model: PathBuf::from(
                "~/.local/share/navi/models/wakeword/melspectrogram.onnx",
            ),
            embedding_model: PathBuf::from(
                "~/.local/share/navi/models/wakeword/embedding_model.onnx",
            ),
            classifier_model: PathBuf::from("~/.local/share/navi/models/wakeword/oye_navi.onnx"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VadConfig {
    pub model_path: PathBuf,
    pub speech_threshold: f32,
    pub silence_timeout_ms: u32,
    pub max_listening_secs: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            model_path: PathBuf::from("~/.local/share/navi/models/silero_vad.onnx"),
            speech_threshold: 0.50,
            silence_timeout_ms: 750,
            max_listening_secs: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiveModeConfig {
    pub idle_timeout_secs: u32,
    pub barge_in_enabled: bool,
}

impl Default for LiveModeConfig {
    fn default() -> Self {
        Self {
            idle_timeout_secs: 45,
            barge_in_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SttBackend {
    WhisperCli,
    WhisperHttp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SttConfig {
    pub backend: SttBackend,
    pub binary_path: PathBuf,
    pub model_path: PathBuf,
    pub language: String,
    pub threads: usize,
    pub initial_prompt: String,
    pub http_endpoint: Option<String>,
}

impl Default for SttConfig {
    fn default() -> Self {
        Self {
            backend: SttBackend::WhisperCli,
            binary_path: PathBuf::from("~/.local/bin/whisper-cli"),
            model_path: PathBuf::from("~/.local/share/navi/models/ggml-small-q5_1.bin"),
            language: "es".to_string(),
            threads: 8,
            initial_prompt: "Navi, Niri, Kitty, Neovim, Nobara, Obsidian.".to_string(),
            http_endpoint: Some("http://127.0.0.1:8089/inference".to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    Ollama,
    OpenaiCompatible,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudFallbackConfig {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LlmConfig {
    pub provider: LlmProvider,
    pub base_url: String,
    pub model: String,
    pub vision_model: Option<String>,
    pub num_ctx: u32,
    pub temperature: f32,
    pub prewarm_on_listening: bool,
    pub keep_alive_idle: String,
    pub keep_alive_live: String,
    pub unload_on_live_exit: bool,
    pub cloud_fallback: Option<CloudFallbackConfig>,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: LlmProvider::Ollama,
            base_url: "http://127.0.0.1:11434".to_string(),
            model: "qwen2.5:3b".to_string(),
            vision_model: Some("qwen3-vl:2b".to_string()),
            num_ctx: 4096,
            temperature: 0.3,
            prewarm_on_listening: true,
            keep_alive_idle: "45s".to_string(),
            keep_alive_live: "2m".to_string(),
            unload_on_live_exit: true,
            cloud_fallback: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TtsConfig {
    pub piper_bin: PathBuf,
    pub model_path: PathBuf,
    pub length_scale: f32,
    pub sentence_streaming: bool,
    pub rvc_endpoint: Option<String>,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            piper_bin: PathBuf::from("~/.local/bin/piper"),
            model_path: PathBuf::from("~/.local/share/navi/models/es_MX-claude-high.onnx"),
            length_scale: 0.95,
            sentence_streaming: true,
            rvc_endpoint: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopConfig {
    pub niri_enabled: bool,
    pub kitty_socket_prefix: String,
    pub neovim_enabled: bool,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            niri_enabled: true,
            kitty_socket_prefix: "/tmp/kitty-".to_string(),
            neovim_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PolicyConfig {
    pub confirmation_ttl_secs: u32,
    pub safe_terminal_prefixes: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            confirmation_ttl_secs: 20,
            safe_terminal_prefixes: vec![
                "git status".to_string(),
                "git diff".to_string(),
                "git log".to_string(),
                "ls".to_string(),
                "pwd".to_string(),
                "cargo test".to_string(),
                "cargo check".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    pub sqlite_path: PathBuf,
    pub vault_path: PathBuf,
    pub max_recent_turns: usize,
    pub fts_result_limit: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            sqlite_path: PathBuf::from("~/.local/share/navi/memory.db"),
            vault_path: PathBuf::from("~/NaviVault"),
            max_recent_turns: 10,
            fts_result_limit: 5,
        }
    }
}

/// Expands a leading `~` or `~/` segment against `home`, leaving all other paths intact.
pub fn expand_tilde(path: &Path, home: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        path.to_path_buf()
    }
}

fn current_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

impl NaviConfig {
    /// Resolves the config file path from explicit values (`NAVI_CONFIG`, `XDG_CONFIG_HOME`, `HOME`).
    pub fn resolve_path_with(
        navi_config_env: Option<&str>,
        xdg_config_home: Option<&str>,
        home_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        if let Some(explicit) = navi_config_env.map(str::trim).filter(|s| !s.is_empty()) {
            let p = PathBuf::from(explicit);
            return Some(match home_dir {
                Some(home) => expand_tilde(&p, home),
                None => p,
            });
        }

        if let Some(xdg) = xdg_config_home.map(str::trim).filter(|s| !s.is_empty()) {
            let base = match home_dir {
                Some(home) => expand_tilde(Path::new(xdg), home),
                None => PathBuf::from(xdg),
            };
            return Some(base.join("navi").join("config.toml"));
        }

        home_dir.map(|h| h.join(".config").join("navi").join("config.toml"))
    }

    /// Resolves the default configuration path using the process environment.
    pub fn resolve_default_path() -> Option<PathBuf> {
        let navi_env = std::env::var(CONFIG_ENV_VAR).ok();
        let xdg_env = std::env::var("XDG_CONFIG_HOME").ok();
        let home = current_home_dir();
        Self::resolve_path_with(navi_env.as_deref(), xdg_env.as_deref(), home.as_deref())
    }

    /// Parses a TOML string, expands `~/` paths when `home` is provided, and validates all fields.
    pub fn from_toml_str(
        content: &str,
        source_path: &Path,
        home: Option<&Path>,
    ) -> Result<Self, ConfigError> {
        let mut cfg: Self = toml::from_str(content).map_err(|source| ConfigError::Parse {
            path: source_path.to_path_buf(),
            source,
        })?;

        if let Some(home_dir) = home {
            cfg.expand_paths(home_dir);
        }

        cfg.validate()?;
        Ok(cfg)
    }

    /// Loads and validates configuration from an explicit file path.
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let content = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let home = current_home_dir();
        Self::from_toml_str(&content, path, home.as_deref())
    }

    /// Loads configuration from `NAVI_CONFIG` or `~/.config/navi/config.toml`.
    ///
    /// If `NAVI_CONFIG` is explicitly set, a missing file is treated as an error.
    /// If using the default path and no file exists yet, returns validated defaults with expanded paths.
    pub fn load_or_default() -> Result<(Self, Option<PathBuf>), ConfigError> {
        let explicit_env = std::env::var(CONFIG_ENV_VAR)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if let Some(path) = Self::resolve_default_path()
            && (explicit_env.is_some() || path.exists())
        {
            let cfg = Self::load_from_path(&path)?;
            return Ok((cfg, Some(path)));
        }

        let mut cfg = Self::default();
        if let Some(home) = current_home_dir() {
            cfg.expand_paths(&home);
        }
        cfg.validate()?;
        Ok((cfg, None))
    }

    /// Expands all user-home (`~/`) paths across every configuration section.
    pub fn expand_paths(&mut self, home: &Path) {
        if let Some(ref sock) = self.daemon.socket_path {
            self.daemon.socket_path = Some(expand_tilde(sock, home));
        }
        self.wakeword.melspectrogram_model =
            expand_tilde(&self.wakeword.melspectrogram_model, home);
        self.wakeword.embedding_model = expand_tilde(&self.wakeword.embedding_model, home);
        self.wakeword.classifier_model = expand_tilde(&self.wakeword.classifier_model, home);
        self.vad.model_path = expand_tilde(&self.vad.model_path, home);
        self.stt.binary_path = expand_tilde(&self.stt.binary_path, home);
        self.stt.model_path = expand_tilde(&self.stt.model_path, home);
        self.tts.piper_bin = expand_tilde(&self.tts.piper_bin, home);
        self.tts.model_path = expand_tilde(&self.tts.model_path, home);
        self.memory.sqlite_path = expand_tilde(&self.memory.sqlite_path, home);
        self.memory.vault_path = expand_tilde(&self.memory.vault_path, home);
    }

    /// Validates numeric ranges, non-empty required strings, and cross-field constraints.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.audio.sample_rate_hz == 0 {
            return Err(ConfigError::Validation(
                "audio.sample_rate_hz must be greater than 0".to_string(),
            ));
        }
        if self.audio.ring_buffer_secs == 0 {
            return Err(ConfigError::Validation(
                "audio.ring_buffer_secs must be greater than 0".to_string(),
            ));
        }
        if !(0.0 < self.wakeword.threshold && self.wakeword.threshold <= 1.0) {
            return Err(ConfigError::Validation(
                "wakeword.threshold must be within (0.0, 1.0]".to_string(),
            ));
        }
        if self.wakeword.enabled && self.wakeword.phrase.trim().is_empty() {
            return Err(ConfigError::Validation(
                "wakeword.phrase must not be empty when wakeword is enabled".to_string(),
            ));
        }
        if !(0.0 < self.vad.speech_threshold && self.vad.speech_threshold <= 1.0) {
            return Err(ConfigError::Validation(
                "vad.speech_threshold must be within (0.0, 1.0]".to_string(),
            ));
        }
        if self.vad.silence_timeout_ms == 0 {
            return Err(ConfigError::Validation(
                "vad.silence_timeout_ms must be greater than 0".to_string(),
            ));
        }
        if self.vad.max_listening_secs == 0 {
            return Err(ConfigError::Validation(
                "vad.max_listening_secs must be greater than 0".to_string(),
            ));
        }
        if self.live_mode.idle_timeout_secs == 0 {
            return Err(ConfigError::Validation(
                "live_mode.idle_timeout_secs must be greater than 0".to_string(),
            ));
        }
        if self.stt.threads == 0 {
            return Err(ConfigError::Validation(
                "stt.threads must be greater than 0".to_string(),
            ));
        }
        if self.stt.language.trim().is_empty() {
            return Err(ConfigError::Validation(
                "stt.language must not be empty".to_string(),
            ));
        }
        if self.stt.backend == SttBackend::WhisperHttp
            && self
                .stt
                .http_endpoint
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ConfigError::Validation(
                "stt.http_endpoint is required when stt.backend = \"whisper_http\"".to_string(),
            ));
        }
        if self.llm.base_url.trim().is_empty() {
            return Err(ConfigError::Validation(
                "llm.base_url must not be empty".to_string(),
            ));
        }
        if self.llm.model.trim().is_empty() {
            return Err(ConfigError::Validation(
                "llm.model must not be empty".to_string(),
            ));
        }
        if self.llm.num_ctx < 512 {
            return Err(ConfigError::Validation(
                "llm.num_ctx must be at least 512".to_string(),
            ));
        }
        if !(0.0..=2.0).contains(&self.llm.temperature) {
            return Err(ConfigError::Validation(
                "llm.temperature must be within [0.0, 2.0]".to_string(),
            ));
        }
        if self.llm.provider == LlmProvider::OpenaiCompatible {
            crate::cognitive::cloud::validate_cloud_base_url(&self.llm.base_url)
                .map_err(ConfigError::Validation)?;
        }
        if let Some(ref cloud) = self.llm.cloud_fallback
            && cloud.enabled
        {
            if cloud.base_url.trim().is_empty()
                || cloud.model.trim().is_empty()
                || cloud.api_key_env.trim().is_empty()
            {
                return Err(ConfigError::Validation(
                    "llm.cloud_fallback requires non-empty base_url, model, and api_key_env when enabled"
                        .to_string(),
                ));
            }
            crate::cognitive::cloud::validate_cloud_base_url(&cloud.base_url)
                .map_err(ConfigError::Validation)?;
        }
        if !(self.tts.length_scale.is_finite() && self.tts.length_scale > 0.0) {
            return Err(ConfigError::Validation(
                "tts.length_scale must be a positive finite number".to_string(),
            ));
        }
        if let Some(ref endpoint) = self.tts.rvc_endpoint
            && !endpoint.trim().is_empty()
        {
            crate::synthesis::rvc::validate_rvc_endpoint(endpoint)
                .map_err(|e| ConfigError::Validation(format!("tts.rvc_endpoint: {e}")))?;
        }
        if self.policy.confirmation_ttl_secs == 0 {
            return Err(ConfigError::Validation(
                "policy.confirmation_ttl_secs must be greater than 0".to_string(),
            ));
        }
        if self.memory.max_recent_turns == 0 {
            return Err(ConfigError::Validation(
                "memory.max_recent_turns must be greater than 0".to_string(),
            ));
        }
        if self.memory.fts_result_limit == 0 {
            return Err(ConfigError::Validation(
                "memory.fts_result_limit must be greater than 0".to_string(),
            ));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config_is_valid() {
        let mut cfg = NaviConfig::default();
        cfg.expand_paths(Path::new("/home/testuser"));
        assert!(cfg.validate().is_ok());
        assert_eq!(
            cfg.memory.sqlite_path,
            PathBuf::from("/home/testuser/.local/share/navi/memory.db")
        );
        assert_eq!(
            cfg.memory.vault_path,
            PathBuf::from("/home/testuser/NaviVault")
        );
    }

    #[test]
    fn test_expand_tilde_handles_tilde_absolute_and_relative() {
        let home = Path::new("/home/alice");
        assert_eq!(
            expand_tilde(Path::new("~"), home),
            PathBuf::from("/home/alice")
        );
        assert_eq!(
            expand_tilde(Path::new("~/NaviVault/notes.md"), home),
            PathBuf::from("/home/alice/NaviVault/notes.md")
        );
        assert_eq!(
            expand_tilde(Path::new("/var/run/navi.sock"), home),
            PathBuf::from("/var/run/navi.sock")
        );
        assert_eq!(
            expand_tilde(Path::new("relative/memory.db"), home),
            PathBuf::from("relative/memory.db")
        );
    }

    #[test]
    fn test_partial_toml_overrides_merge_with_defaults() {
        let raw = r#"
[llm]
model = "qwen3:4b"
num_ctx = 8192

[memory]
vault_path = "~/CustomVault"
"#;
        let cfg =
            NaviConfig::from_toml_str(raw, Path::new("test.toml"), Some(Path::new("/home/bob")))
                .expect("partial config should parse cleanly");

        assert_eq!(cfg.llm.model, "qwen3:4b");
        assert_eq!(cfg.llm.num_ctx, 8192);
        assert_eq!(cfg.llm.base_url, "http://127.0.0.1:11434");
        assert_eq!(cfg.wakeword.phrase, "Oye Navi");
        assert_eq!(
            cfg.memory.vault_path,
            PathBuf::from("/home/bob/CustomVault")
        );
    }

    #[test]
    fn test_invalid_toml_syntax_returns_parse_error() {
        let raw = "[llm\nmodel = broken";
        let err = NaviConfig::from_toml_str(raw, Path::new("broken.toml"), None).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }));
    }

    #[test]
    fn test_unknown_field_rejected() {
        let raw = r#"
[llm]
prewarm_on_listning = true
"#;
        let err = NaviConfig::from_toml_str(raw, Path::new("typo.toml"), None).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }));
    }

    #[test]
    fn test_validation_rejects_invalid_ranges() {
        let cases = [
            ("[wakeword]\nthreshold = 1.5\n", "wakeword.threshold"),
            ("[vad]\nsilence_timeout_ms = 0\n", "vad.silence_timeout_ms"),
            ("[llm]\nnum_ctx = 128\n", "llm.num_ctx"),
            ("[llm]\nmodel = \"  \"\n", "llm.model"),
            (
                "[stt]\nbackend = \"whisper_http\"\nhttp_endpoint = \"\"\n",
                "stt.http_endpoint",
            ),
            ("[tts]\nlength_scale = 0.0\n", "tts.length_scale"),
        ];

        for (raw, expected_field) in cases {
            let err = NaviConfig::from_toml_str(raw, Path::new("bad.toml"), None).unwrap_err();
            match err {
                ConfigError::Validation(msg) => {
                    assert!(
                        msg.contains(expected_field),
                        "expected error mentioning '{expected_field}', got '{msg}'"
                    );
                }
                other => panic!("expected Validation error for '{expected_field}', got {other:?}"),
            }
        }
    }

    #[test]
    fn test_resolve_path_precedence() {
        let home = Path::new("/home/alice");

        // 1. NAVI_CONFIG wins over XDG_CONFIG_HOME and HOME
        let explicit =
            NaviConfig::resolve_path_with(Some("~/custom/navi.toml"), Some("/xdg"), Some(home));
        assert_eq!(
            explicit,
            Some(PathBuf::from("/home/alice/custom/navi.toml"))
        );

        // 2. XDG_CONFIG_HOME wins over HOME default
        let xdg = NaviConfig::resolve_path_with(None, Some("/etc/xdg-custom"), Some(home));
        assert_eq!(xdg, Some(PathBuf::from("/etc/xdg-custom/navi/config.toml")));

        // 3. HOME fallback
        let default = NaviConfig::resolve_path_with(None, None, Some(home));
        assert_eq!(
            default,
            Some(PathBuf::from("/home/alice/.config/navi/config.toml"))
        );
    }
}
