use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize)]
pub struct AppConfig {
    pub audio: AudioConfig,
    pub server: ServerConfig,
    pub mqtt: MqttConfig,
    pub tts: TtsConfig,
    pub vision: VisionConfig,
    #[serde(default)]
    pub telegram: TelegramConfig,
    pub llm: LlmConfig,
    pub wake_words: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AudioConfig {
    #[serde(default)]
    pub input_device: Option<String>,
    #[serde(default)]
    pub output_device: Option<String>,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
    #[serde(default = "default_channels")]
    pub channels: u16,
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
}

fn default_sample_rate() -> u32 {
    16000
}
fn default_channels() -> u16 {
    1
}
fn default_vad_threshold() -> f32 {
    0.05
}

#[derive(Clone, Debug, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_web_dir")]
    pub web_dir: PathBuf,
}

fn default_host() -> String {
    "0.0.0.0".into()
}
fn default_port() -> u16 {
    8080
}
fn default_web_dir() -> PathBuf {
    PathBuf::from("web")
}

#[derive(Clone, Debug, Deserialize)]
pub struct MqttConfig {
    #[serde(default = "default_mqtt_host")]
    pub host: String,
    #[serde(default = "default_mqtt_port")]
    pub port: u16,
    #[serde(default = "default_mqtt_client_id")]
    pub client_id: String,
}

fn default_mqtt_host() -> String {
    "localhost".into()
}
fn default_mqtt_port() -> u16 {
    1883
}
fn default_mqtt_client_id() -> String {
    "bmo-assistant".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct TtsConfig {
    #[serde(default = "default_sidecar_url")]
    pub sidecar_url: String,
}

fn default_sidecar_url() -> String {
    "http://127.0.0.1:5005".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct VisionConfig {
    #[serde(default = "default_camera_device")]
    pub camera_device: String,
    #[serde(default = "default_model_dir")]
    pub model_dir: PathBuf,
    #[serde(default = "default_object_model")]
    pub object_model: String,
    #[serde(default = "default_vision_enabled")]
    pub enabled: bool,
    #[serde(default = "default_camera_fps")]
    pub camera_fps: u32,
    #[serde(default = "default_cat_confidence")]
    pub cat_confidence: f32,
    #[serde(default = "default_cat_enter_frames")]
    pub cat_enter_frames: u32,
    #[serde(default = "default_cat_exit_frames")]
    pub cat_exit_frames: u32,
}

fn default_camera_device() -> String {
    "/dev/video0".into()
}
fn default_model_dir() -> PathBuf {
    PathBuf::from("models")
}
fn default_object_model() -> String {
    "hailo/yolov8s-coco.hef".into()
}
fn default_vision_enabled() -> bool {
    false
}
fn default_camera_fps() -> u32 {
    5
}
fn default_cat_confidence() -> f32 {
    0.35
}
fn default_cat_enter_frames() -> u32 {
    2
}
fn default_cat_exit_frames() -> u32 {
    10
}

/// Telegram bot configuration.
///
/// `bot_token` can come from either `config.toml` or the `BMO_TELEGRAM_TOKEN`
/// environment variable (in `secrets.env`). The env var takes precedence.
#[derive(Clone, Debug, Deserialize, Default)]
pub struct TelegramConfig {
    #[serde(default)]
    pub bot_token: Option<String>,
}

/// LLM configuration for local model inference.
///
/// `system_prompt` defines BMO's personality in Spanish.
#[derive(Clone, Debug, Deserialize)]
pub struct LlmConfig {
    #[serde(default = "default_llm_path")]
    pub model_path: PathBuf,
    #[serde(default = "default_context_size")]
    pub context_size: usize,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
}

fn default_llm_path() -> PathBuf {
    PathBuf::from("models/llm.gguf")
}
fn default_context_size() -> usize {
    4096
}
fn default_system_prompt() -> String {
    // Single source of truth lives in `llm::prompt::BMO_SYSTEM_PROMPT`.
    // This delegation keeps config behavior consistent with the Rust
    // constant without redefining the persona in two places.
    crate::llm::prompt::default_prompt()
}

impl AppConfig {
    /// Load configuration from file, then overlay with environment variables.
    ///
    /// Config path: `$BMO_CONFIG` or `config.toml` (default).
    pub fn load() -> anyhow::Result<Self> {
        let config_path = std::env::var("BMO_CONFIG").unwrap_or_else(|_| "config.toml".to_string());

        let content = std::fs::read_to_string(&config_path)?;
        let mut config: Self = toml::from_str(&content)?;

        // Overlay secrets from environment (env vars take precedence over config.toml)
        if let Ok(token) = std::env::var("BMO_TELEGRAM_TOKEN") {
            if !token.is_empty() {
                config.telegram.bot_token = Some(token);
            }
        }

        config.validate()?;
        Ok(config)
    }

    /// Validate configuration values.
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.audio.sample_rate > 0,
            "audio.sample_rate must be positive"
        );
        anyhow::ensure!(self.audio.channels > 0, "audio.channels must be positive");
        anyhow::ensure!(
            (0.0..=1.0).contains(&self.audio.vad_threshold),
            "audio.vad_threshold must be in [0, 1]"
        );
        anyhow::ensure!(self.server.port > 0, "server.port must be positive");
        anyhow::ensure!(
            !self.mqtt.client_id.trim().is_empty(),
            "mqtt.client_id must not be empty"
        );
        anyhow::ensure!(
            !self.vision.camera_device.trim().is_empty(),
            "vision.camera_device must not be empty"
        );
        anyhow::ensure!(
            (1..=30).contains(&self.vision.camera_fps),
            "vision.camera_fps must be in [1, 30]"
        );
        anyhow::ensure!(
            (0.0..=1.0).contains(&self.vision.cat_confidence),
            "vision.cat_confidence must be in [0, 1]"
        );
        anyhow::ensure!(
            self.vision.cat_enter_frames > 0,
            "vision.cat_enter_frames must be positive"
        );
        anyhow::ensure!(
            self.vision.cat_exit_frames > 0,
            "vision.cat_exit_frames must be positive"
        );
        anyhow::ensure!(!self.wake_words.is_empty(), "wake_words must not be empty");
        anyhow::ensure!(
            self.wake_words.iter().all(|configured| {
                crate::audio::wakeword::WakeWord::ALL
                    .iter()
                    .any(|wake_word| wake_word.matches_config(configured))
            }),
            "wake_words must contain only BMO, Hey BMO, or Oye BMO"
        );
        anyhow::ensure!(
            self.llm.context_size > 0,
            "llm.context_size must be positive"
        );
        tracing::info!("Configuration validated successfully");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_minimal_config() {
        let toml_str = r#"
wake_words = ["BMO"]
[audio]
[server]
[mqtt]
[tts]
[vision]
[llm]
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.audio.sample_rate, 16000);
        assert_eq!(config.server.port, 8080);
        assert_eq!(config.mqtt.host, "localhost");
    }

    #[test]
    fn test_validation_rejects_invalid_values() {
        let toml_str = r#"
wake_words = ["BMO"]
[audio]
sample_rate = 0
[server]
[mqtt]
[tts]
[vision]
[llm]
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_telegram_defaults_to_none() {
        let toml_str = r#"
wake_words = ["BMO"]
[audio]
[server]
[mqtt]
[tts]
[vision]
[llm]
"#;
        let config: AppConfig = toml::from_str(toml_str).unwrap();
        assert!(config.telegram.bot_token.is_none());
    }
}
