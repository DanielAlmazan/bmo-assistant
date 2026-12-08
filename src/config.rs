use serde::Deserialize;
use std::path::PathBuf;

/// HailoRT VDevice group shared by every process that uses the Hailo-10H.
///
/// Both the vision pipeline (`hailonet vdevice-group-id=...`) and the LLM
/// bridge (`HAILO_BMO_VDEVICE_GROUP`) must use the same group: the default
/// group ("UNIQUE") takes the NPU exclusively, so whichever starts second
/// fails with `HAILO_OUT_OF_PHYSICAL_DEVICES`. The Hailo-10H shares the
/// device across processes with its round-robin scheduler and needs no
/// HailoRT service for it.
#[cfg_attr(
    not(any(feature = "hailo-vision", feature = "hailo-llm")),
    allow(dead_code)
)]
pub const HAILO_VDEVICE_GROUP: &str = "SHARED";

#[derive(Clone, Debug, Deserialize)]
pub struct AppConfig {
    pub audio: AudioConfig,
    pub server: ServerConfig,
    pub mqtt: MqttConfig,
    /// Matter devices through python-matter-server; off without a URL.
    #[serde(default)]
    pub matter: MatterConfig,
    pub tts: TtsConfig,
    pub vision: VisionConfig,
    #[serde(default)]
    pub wake_word: WakeWordConfig,
    #[serde(default)]
    pub telegram: TelegramConfig,
    pub llm: LlmConfig,
    pub wake_words: Vec<String>,
    /// Place for the `get_weather` tool.
    #[serde(default)]
    pub weather: WeatherConfig,
}

/// Where `get_weather` reports the weather for (Open-Meteo coordinates).
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WeatherConfig {
    /// Name used in replies ("Ahora en Madrid…").
    #[serde(default = "default_weather_place")]
    pub place: String,
    /// Latitude in degrees.
    #[serde(default = "default_weather_latitude")]
    pub latitude: f64,
    /// Longitude in degrees.
    #[serde(default = "default_weather_longitude")]
    pub longitude: f64,
    /// IANA time zone, so "hoy" and "mañana" follow local days.
    #[serde(default = "default_weather_timezone")]
    pub timezone: String,
}

impl WeatherConfig {
    /// Overlays the per-house values from the environment (`.env`):
    /// `BMO_WEATHER_PLACE`, `BMO_WEATHER_LATITUDE`, `BMO_WEATHER_LONGITUDE`
    /// and `BMO_WEATHER_TIMEZONE`. Empty variables are ignored; a coordinate
    /// that is not a number or out of range is an error, so a typo never
    /// silently reports another city's weather.
    pub fn apply_env(&mut self, var: impl Fn(&str) -> Option<String>) -> anyhow::Result<()> {
        let get = |name: &str| {
            var(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(place) = get("BMO_WEATHER_PLACE") {
            self.place = place;
        }
        if let Some(timezone) = get("BMO_WEATHER_TIMEZONE") {
            self.timezone = timezone;
        }
        for (name, slot, limit) in [
            ("BMO_WEATHER_LATITUDE", &mut self.latitude, 90.0),
            ("BMO_WEATHER_LONGITUDE", &mut self.longitude, 180.0),
        ] {
            if let Some(raw) = get(name) {
                let value: f64 = raw.parse().map_err(|_| {
                    anyhow::anyhow!("{name} must be a number in degrees, got {raw:?}")
                })?;
                anyhow::ensure!(
                    value.is_finite() && value.abs() <= limit,
                    "{name} must be between -{limit} and {limit}"
                );
                *slot = value;
            }
        }
        Ok(())
    }
}

impl Default for WeatherConfig {
    fn default() -> Self {
        Self {
            place: default_weather_place(),
            latitude: default_weather_latitude(),
            longitude: default_weather_longitude(),
            timezone: default_weather_timezone(),
        }
    }
}

// A neutral placeholder (central Madrid). The real place is per house and
// goes in `.env` (`BMO_WEATHER_*`, see `WeatherConfig::apply_env`), so it
// never lands in the repository.
fn default_weather_place() -> String {
    "Madrid".to_string()
}
fn default_weather_latitude() -> f64 {
    40.417
}
fn default_weather_longitude() -> f64 {
    -3.704
}
fn default_weather_timezone() -> String {
    "Europe/Madrid".to_string()
}

/// Runtime configuration for the wake-word engine.
///
/// The configured words use Spanish phonetics: BMO is pronounced «Bimo».
#[derive(Clone, Debug, Deserialize)]
pub struct WakeWordConfig {
    #[serde(default)]
    pub engine: WakeWordEngineKind,
    #[serde(default = "default_openwakeword_python_path")]
    pub openwakeword_python_path: PathBuf,
    #[serde(default = "default_openwakeword_worker_path")]
    pub openwakeword_worker_path: PathBuf,
    #[serde(default = "default_openwakeword_model_path")]
    pub openwakeword_model_path: PathBuf,
    #[serde(default = "default_wake_word_sensitivity")]
    pub sensitivity: f32,
    /// Python interpreter for the Vosk worker (needs the `vosk` package).
    #[serde(default = "default_openwakeword_python_path")]
    pub vosk_python_path: PathBuf,
    /// Vosk wake-word worker script.
    #[serde(default = "default_vosk_worker_path")]
    pub vosk_worker_path: PathBuf,
    /// Directory of a stock Spanish Vosk model.
    #[serde(default = "default_vosk_model_path")]
    pub vosk_model_path: PathBuf,
    /// 80 ms frames a partial «Bimo» must hold before it counts.
    #[serde(default = "default_vosk_stable_frames")]
    pub vosk_stable_frames: u32,
}

impl Default for WakeWordConfig {
    fn default() -> Self {
        Self {
            engine: WakeWordEngineKind::Disabled,
            openwakeword_python_path: default_openwakeword_python_path(),
            openwakeword_worker_path: default_openwakeword_worker_path(),
            openwakeword_model_path: default_openwakeword_model_path(),
            sensitivity: default_wake_word_sensitivity(),
            vosk_python_path: default_openwakeword_python_path(),
            vosk_worker_path: default_vosk_worker_path(),
            vosk_model_path: default_vosk_model_path(),
            vosk_stable_frames: default_vosk_stable_frames(),
        }
    }
}

/// Supported wake-word engines.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WakeWordEngineKind {
    /// Do not activate the local microphone pipeline.
    Disabled,
    /// OpenWakeWord with a locally stored custom ONNX model.
    #[serde(rename = "openwakeword")]
    OpenWakeWord,
    /// Vosk with a stock Spanish model and a closed grammar; no training.
    Vosk,
}

impl Default for WakeWordEngineKind {
    fn default() -> Self {
        Self::Disabled
    }
}

fn default_wake_word_sensitivity() -> f32 {
    0.65
}

fn default_openwakeword_python_path() -> PathBuf {
    PathBuf::from("scripts/venv_wakeword/bin/python")
}

fn default_openwakeword_worker_path() -> PathBuf {
    PathBuf::from("scripts/openwakeword_worker.py")
}

fn default_vosk_worker_path() -> PathBuf {
    PathBuf::from("scripts/vosk_wakeword_worker.py")
}

fn default_vosk_model_path() -> PathBuf {
    PathBuf::from("models/vosk/vosk-model-small-es-0.42")
}

fn default_vosk_stable_frames() -> u32 {
    4
}

fn default_openwakeword_model_path() -> PathBuf {
    PathBuf::from("models/wakewords/bmo_es.onnx")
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
    /// Required quiet period before a new wake-word attempt.
    #[serde(default = "default_wake_word_min_silence_ms")]
    pub wake_word_min_silence_ms: u32,
    /// Maximum duration after speech starts in which a wake word can match.
    #[serde(default = "default_wake_word_detection_window_ms")]
    pub wake_word_detection_window_ms: u32,
    /// Input channel sent to the wake word and Whisper from a multichannel
    /// microphone; unset averages them all. Speech detection always uses the
    /// average. The ReSpeaker XVF3800 transcribes best with 1 (its ASR
    /// beam); see `audio::capture::downmix`.
    #[serde(default)]
    pub capture_channel: Option<u16>,
    /// Optional low-frequency confirmation from the ReSpeaker XVF3800 USB API.
    #[serde(default)]
    pub respeaker_vad: RespeakerVadConfig,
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
fn default_wake_word_min_silence_ms() -> u32 {
    700
}
fn default_wake_word_detection_window_ms() -> u32 {
    1200
}

/// Optional low-frequency VAD confirmation from the ReSpeaker XVF3800 USB API.
#[derive(Clone, Debug, Deserialize)]
pub struct RespeakerVadConfig {
    /// Enables the monitor; local VAD remains the fallback when disabled or unavailable.
    #[serde(default)]
    pub enabled: bool,
    /// Auto-selected-beam energy above which the monitor reports speech.
    #[serde(default)]
    pub minimum_energy: f32,
    /// Interval between read-only USB control requests.
    #[serde(default = "default_respeaker_vad_poll_interval_ms")]
    pub poll_interval_ms: u32,
}

impl Default for RespeakerVadConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            minimum_energy: 0.0,
            poll_interval_ms: default_respeaker_vad_poll_interval_ms(),
        }
    }
}

fn default_respeaker_vad_poll_interval_ms() -> u32 {
    200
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

/// Where BMO finds the Matter controller (python-matter-server).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct MatterConfig {
    /// Its WebSocket API, e.g. `ws://127.0.0.1:5580/ws`. `None` (or an
    /// empty string) leaves Matter off.
    #[serde(default)]
    pub url: Option<String>,
}

impl MatterConfig {
    /// The URL to connect to, if Matter is on.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref().map(str::trim).filter(|u| !u.is_empty())
    }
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
    /// Keep the WAV of every synthesized phrase, per voice, and serve
    /// repeats from disk (see `tts::cache`).
    #[serde(default = "default_true")]
    pub cache: bool,
    /// Where the phrase cache lives (one folder per voice).
    #[serde(default = "default_tts_cache_dir")]
    pub cache_dir: PathBuf,
    /// Size limit of the phrase cache; least recently used phrases go first.
    #[serde(default = "default_tts_cache_max_mb")]
    pub cache_max_mb: u64,
}

impl Default for TtsConfig {
    fn default() -> Self {
        Self {
            sidecar_url: default_sidecar_url(),
            cache: true,
            cache_dir: default_tts_cache_dir(),
            cache_max_mb: default_tts_cache_max_mb(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_tts_cache_dir() -> PathBuf {
    PathBuf::from("data/cache/tts/phrases")
}

fn default_tts_cache_max_mb() -> u64 {
    // The 1,440 pre-warmed times alone take ~150 MB.
    600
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
        config.weather.apply_env(|name| std::env::var(name).ok())?;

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
        anyhow::ensure!(
            (50..=5_000).contains(&self.audio.wake_word_min_silence_ms),
            "audio.wake_word_min_silence_ms must be in [50, 5000]"
        );
        anyhow::ensure!(
            (100..=5_000).contains(&self.audio.wake_word_detection_window_ms),
            "audio.wake_word_detection_window_ms must be in [100, 5000]"
        );
        anyhow::ensure!(
            self.audio.respeaker_vad.minimum_energy.is_finite()
                && self.audio.respeaker_vad.minimum_energy >= 0.0,
            "audio.respeaker_vad.minimum_energy must be finite and non-negative"
        );
        anyhow::ensure!(
            (20..=1_000).contains(&self.audio.respeaker_vad.poll_interval_ms),
            "audio.respeaker_vad.poll_interval_ms must be in [20, 1000]"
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
            (0.0..=1.0).contains(&self.wake_word.sensitivity),
            "wake_word.sensitivity must be in [0, 1]"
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

    #[cfg(feature = "hailo-vision")]
    #[test]
    fn vision_uses_the_shared_hailo_vdevice_group() {
        assert_eq!(crate::vision::hailo::VDEVICE_GROUP, HAILO_VDEVICE_GROUP);
    }

    use super::*;

    #[test]
    fn weather_place_comes_from_the_environment() {
        let mut weather = WeatherConfig::default();
        let env = |name: &str| match name {
            "BMO_WEATHER_PLACE" => Some("Lugo".to_string()),
            "BMO_WEATHER_LATITUDE" => Some(" 43.01 ".to_string()),
            "BMO_WEATHER_LONGITUDE" => Some("-7.56".to_string()),
            "BMO_WEATHER_TIMEZONE" => Some(String::new()),
            _ => None,
        };
        weather.apply_env(env).expect("valid env");
        assert_eq!(weather.place, "Lugo");
        assert_eq!(weather.latitude, 43.01);
        assert_eq!(weather.longitude, -7.56);
        assert_eq!(weather.timezone, "Europe/Madrid");
    }

    #[test]
    fn weather_env_rejects_bad_coordinates() {
        for (name, raw) in [
            ("BMO_WEATHER_LATITUDE", "91"),
            ("BMO_WEATHER_LONGITUDE", "-181"),
            ("BMO_WEATHER_LATITUDE", "cuarenta"),
        ] {
            let mut weather = WeatherConfig::default();
            let env = |n: &str| (n == name).then(|| raw.to_string());
            assert!(weather.apply_env(env).is_err(), "{name}={raw}");
        }
    }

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
    fn test_validation_rejects_invalid_respeaker_vad_poll_interval() {
        let toml_str = r#"
wake_words = ["BMO"]
[audio]
[audio.respeaker_vad]
poll_interval_ms = 1
[server]
[mqtt]
[tts]
[vision]
[llm]
"#;
        let config: AppConfig = toml::from_str(toml_str).expect("test configuration must parse");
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
