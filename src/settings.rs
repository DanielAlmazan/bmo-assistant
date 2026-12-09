//! User-editable runtime settings, persisted to `data/settings.json`.
//!
//! Unlike [`crate::config::AppConfig`] (static, read once at boot), these
//! settings are changed from the web UI (`/ajustes`) and Telegram
//! (`/ajustes`) while BMO is running. Every change is validated, written
//! atomically to disk and then broadcast through a [`watch`] channel, so the
//! vision runtime and the alert notifier pick it up on their next frame or
//! alert without a restart.
//!
//! `config.toml`'s `[vision] enabled` is still the hard switch that decides
//! whether the vision runtime (camera + Hailo) is started at all;
//! [`RuntimeSettings::cat_detection`] pauses or resumes inference inside an
//! already running runtime.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::NaiveTime;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Mutex, watch};

/// Default location, relative to the service working directory. `data/` is
/// the only directory the systemd unit can write to.
const DEFAULT_SETTINGS_PATH: &str = "data/settings.json";
/// Upper bound for the alert cooldown: one day.
pub const MAX_ALERT_COOLDOWN_MINUTES: u32 = 24 * 60;
/// Accepted range for [`RuntimeSettings::cat_min_confidence_percent`].
pub const CAT_CONFIDENCE_PERCENT_RANGE: std::ops::RangeInclusive<u8> = 10..=95;
/// Refuse to parse settings files larger than this; a legitimate one is tiny.
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// Errors raised while validating or persisting settings.
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("invalid setting: {0}")]
    Invalid(String),
    #[error("failed to persist settings: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to encode settings: {0}")]
    Encode(#[from] serde_json::Error),
}

/// Daily window during which cat alerts may be sent.
///
/// When `start > end` the window wraps past midnight (e.g. 22:00–07:00).
/// Times are local to the device's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertSchedule {
    /// `false` means alerts are allowed at any time; the times are kept so
    /// re-enabling the window restores the previous choice.
    pub enabled: bool,
    /// Inclusive start of the window, serialized as `HH:MM`.
    #[serde(with = "hhmm")]
    pub start: NaiveTime,
    /// Exclusive end of the window, serialized as `HH:MM`.
    #[serde(with = "hhmm")]
    pub end: NaiveTime,
}

impl Default for AlertSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            start: NaiveTime::from_hms_opt(9, 0, 0).unwrap_or_default(),
            end: NaiveTime::from_hms_opt(23, 0, 0).unwrap_or_default(),
        }
    }
}

impl AlertSchedule {
    /// Whether an alert at local time `time` falls inside the window.
    pub fn allows(&self, time: NaiveTime) -> bool {
        if !self.enabled {
            return true;
        }
        if self.start < self.end {
            self.start <= time && time < self.end
        } else {
            time >= self.start || time < self.end
        }
    }

    fn validate(&self) -> Result<(), SettingsError> {
        if self.enabled && self.start == self.end {
            return Err(SettingsError::Invalid(
                "el horario de avisos necesita horas de inicio y fin distintas".into(),
            ));
        }
        Ok(())
    }
}

/// Per-camera overrides of the cat settings, keyed by camera id
/// ([`crate::cameras::MAIN_ID`], `cam2`…).
///
/// The general switches in [`RuntimeSettings`] are the master: a camera
/// detects (or alerts) only when both the general switch and its own are on.
/// A camera without an entry uses the defaults (both on, general confidence).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraSettings {
    /// Name shown to users instead of the configured one (`BMO_CAMERA<N>_NAME`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Run the cat detector on this camera.
    pub cat_detection: bool,
    /// Send Telegram alerts for cats seen by this camera.
    pub cat_alerts: bool,
    /// This camera's minimum confidence; `None` uses the general one.
    pub cat_min_confidence_percent: Option<u8>,
    /// This camera watches the litter box: its cats feed the litter log
    /// ([`crate::cat_id::litter`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub litter_box: bool,
    /// Which square of a wide frame the detector looks at, from 0 (left
    /// edge) to 100 (right edge); `None` is the centre. The detector takes
    /// a square model input, so a 16:9 frame is cropped, never squashed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detect_position_percent: Option<u8>,
    /// Record what moves in front of this camera even when the cat detector
    /// sees no cat ([`crate::vision::motion`]). `None` follows `litter_box`:
    /// the litter-box camera must not miss a visit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_detection: Option<bool>,
    /// Loudness of the walkie-talkie on the camera's own speaker, 0 to 100;
    /// `None` is [`SPEAKER_VOLUME_ORIGINAL`], the camera's own level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_volume_percent: Option<u8>,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self {
            name: None,
            cat_detection: true,
            cat_alerts: true,
            cat_min_confidence_percent: None,
            litter_box: false,
            detect_position_percent: None,
            motion_detection: None,
            speaker_volume_percent: None,
        }
    }
}

/// Partial update of one camera's [`CameraSettings`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSettingsPatch {
    /// Absent: unchanged; `null` or blank: back to the configured name.
    #[serde(default, deserialize_with = "double_option")]
    pub name: Option<Option<String>>,
    /// New per-camera detection switch.
    pub cat_detection: Option<bool>,
    /// New per-camera alert switch.
    pub cat_alerts: Option<bool>,
    /// Absent: unchanged; `null`: back to the general confidence; a number:
    /// this camera's own threshold.
    #[serde(default, deserialize_with = "double_option")]
    pub cat_min_confidence_percent: Option<Option<u8>>,
    /// New litter-box mark.
    pub litter_box: Option<bool>,
    /// Absent: unchanged; `null`: back to the centre; a number: where the
    /// detector's square sits (0 left … 100 right).
    #[serde(default, deserialize_with = "double_option")]
    pub detect_position_percent: Option<Option<u8>>,
    /// Absent: unchanged; `null`: follow the litter-box mark; a boolean:
    /// this camera's own motion switch.
    #[serde(default, deserialize_with = "double_option")]
    pub motion_detection: Option<Option<bool>>,
    /// Absent: unchanged; `null`: back to the camera's own level; a number:
    /// the walkie-talkie's loudness on the camera speaker (0 … 100).
    #[serde(default, deserialize_with = "double_option")]
    pub speaker_volume_percent: Option<Option<u8>>,
}

/// Distinguish an absent field (`None`) from an explicit `null` (`Some(None)`).
fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Default detector position: the centre of the frame.
pub const DETECT_POSITION_CENTRE: u8 = 50;

/// Camera speaker volume that plays the message as recorded (no gain).
pub const SPEAKER_VOLUME_ORIGINAL: u8 = 50;

/// Longest camera name accepted, in characters.
pub const MAX_CAMERA_NAME_CHARS: usize = 40;

/// Whether `id` looks like a camera id: `main` or `cam2`…`cam9`.
fn is_camera_id(id: &str) -> bool {
    if id == crate::cameras::MAIN_ID {
        return true;
    }
    match id.strip_prefix("cam") {
        Some(number) if !number.starts_with('0') && number.bytes().all(|b| b.is_ascii_digit()) => number
            .parse::<u16>()
            .is_ok_and(|number| (2..=crate::cameras::MAX_CAMERAS).contains(&number)),
        _ => false,
    }
}

/// Feature toggles editable at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeSettings {
    /// Run the Hailo cat detector on camera frames. When off, the live
    /// preview keeps working but no cat events or alerts are produced.
    pub cat_detection: bool,
    /// Minimum YOLO confidence, in percent, for a detection to count as a
    /// cat. Lower values catch more real cats (e.g. under IR at night) but
    /// also more false positives.
    pub cat_min_confidence_percent: u8,
    /// Discard "cats" whose box lies mostly inside a detected person: the
    /// generic COCO model confuses legs, clothes and chairs next to a
    /// person with cats. Trade-off: a cat on someone's lap is missed.
    pub ignore_cats_on_person: bool,
    /// Send Telegram messages when a cat enters the frame. Events are still
    /// recorded for `/review` when this is off.
    pub cat_alerts: bool,
    /// Daily window for alerts.
    pub alert_schedule: AlertSchedule,
    /// Minimum minutes between two alerts; `0` disables the cooldown.
    pub alert_cooldown_minutes: u32,
    /// Play a short chime when a command succeeds silently (device
    /// orders say nothing, see [`crate::tts::chime`]). Off means total
    /// silence.
    pub confirm_chime: bool,
    /// Tell the Telegram alert chats when part of BMO stops working
    /// ([`crate::health`]).
    pub health_alerts: bool,
    /// Night window in which the face on the Pi's screen sleeps (same
    /// shape as the alert window; `enabled: false` never sleeps).
    pub face_sleep: AlertSchedule,
    /// Minutes asleep before the face screen goes dark; `0` never.
    pub face_screen_off_minutes: u32,
    /// Subtitles on the Pi's face: what BMO says and what it heard.
    pub face_subtitles: bool,
    /// Brightness of the Pi's face, in percent. The HDMI panel has no
    /// backlight control (no sysfs backlight, no DDC/CI), so the face
    /// dims its own pixels.
    pub face_brightness_percent: u8,
    /// Per-camera overrides of the cat settings (see [`CameraSettings`]).
    /// Cameras left at their defaults are not stored.
    pub cameras: BTreeMap<String, CameraSettings>,
}

/// Allowed face brightness, in percent (never fully black: the screen
/// must stay readable enough to find the slider again).
pub const FACE_BRIGHTNESS_PERCENT_RANGE: std::ops::RangeInclusive<u8> = 10..=100;

/// Longest wait before the face screen goes dark.
pub const MAX_FACE_SCREEN_OFF_MINUTES: u32 = 240;

/// Default night window for the face: 23:30–07:30.
fn default_face_sleep() -> AlertSchedule {
    AlertSchedule {
        enabled: true,
        start: NaiveTime::from_hms_opt(23, 30, 0).unwrap_or_default(),
        end: NaiveTime::from_hms_opt(7, 30, 0).unwrap_or_default(),
    }
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            cat_detection: true,
            cat_min_confidence_percent: 60,
            ignore_cats_on_person: true,
            cat_alerts: true,
            alert_schedule: AlertSchedule::default(),
            alert_cooldown_minutes: 0,
            confirm_chime: true,
            health_alerts: true,
            face_sleep: default_face_sleep(),
            face_screen_off_minutes: 10,
            face_subtitles: true,
            face_brightness_percent: 100,
            cameras: BTreeMap::new(),
        }
    }
}

impl RuntimeSettings {
    /// Minimum cat confidence as a fraction in `[0, 1]`.
    pub fn cat_min_confidence(&self) -> f32 {
        f32::from(self.cat_min_confidence_percent) / 100.0
    }

    /// The overrides of camera `id` (defaults when it has none).
    pub fn camera(&self, id: &str) -> CameraSettings {
        self.cameras.get(id).cloned().unwrap_or_default()
    }

    /// Camera `id`'s name as renamed by the user, if it was.
    pub fn camera_name(&self, id: &str) -> Option<&str> {
        self.cameras.get(id).and_then(|camera| camera.name.as_deref())
    }

    /// The camera that watches the litter box, if one is marked.
    pub fn litter_camera(&self) -> Option<&str> {
        self.cameras.iter().find(|(_, camera)| camera.litter_box).map(|(id, _)| id.as_str())
    }

    /// Walkie-talkie loudness on camera `id`'s own speaker, 0 to 100
    /// ([`SPEAKER_VOLUME_ORIGINAL`] unless set).
    pub fn speaker_volume_for(&self, id: &str) -> u8 {
        self.camera(id)
            .speaker_volume_percent
            .unwrap_or(SPEAKER_VOLUME_ORIGINAL)
            .min(100)
    }

    /// Where camera `id`'s detector square sits, 0.0 (left) to 1.0 (right).
    pub fn detect_position_for(&self, id: &str) -> f32 {
        let percent = self
            .camera(id)
            .detect_position_percent
            .unwrap_or(DETECT_POSITION_CENTRE)
            .min(100);
        f32::from(percent) / 100.0
    }

    /// Whether camera `id` records motion events: its own switch, or on for
    /// the litter-box camera when it has none.
    pub fn motion_detection_for(&self, id: &str) -> bool {
        let camera = self.camera(id);
        camera.motion_detection.unwrap_or(camera.litter_box)
    }

    /// Whether the cat detector should run on camera `id`.
    pub fn cat_detection_for(&self, id: &str) -> bool {
        self.cat_detection && self.camera(id).cat_detection
    }

    /// Whether cats seen by camera `id` may be alerted.
    pub fn cat_alerts_for(&self, id: &str) -> bool {
        self.cat_alerts && self.camera(id).cat_alerts
    }

    /// Minimum cat confidence for camera `id`, as a fraction in `[0, 1]`.
    pub fn cat_min_confidence_for(&self, id: &str) -> f32 {
        let percent = self
            .camera(id)
            .cat_min_confidence_percent
            .unwrap_or(self.cat_min_confidence_percent);
        f32::from(percent) / 100.0
    }

    fn validate(&self) -> Result<(), SettingsError> {
        self.alert_schedule.validate()?;
        if !CAT_CONFIDENCE_PERCENT_RANGE.contains(&self.cat_min_confidence_percent) {
            return Err(SettingsError::Invalid(format!(
                "la confianza mínima debe estar entre {} y {} %",
                CAT_CONFIDENCE_PERCENT_RANGE.start(),
                CAT_CONFIDENCE_PERCENT_RANGE.end()
            )));
        }
        if self.face_sleep.enabled && self.face_sleep.start == self.face_sleep.end {
            return Err(SettingsError::Invalid(
                "el horario nocturno de la pantalla necesita horas de inicio y fin distintas"
                    .into(),
            ));
        }
        if self.face_screen_off_minutes > MAX_FACE_SCREEN_OFF_MINUTES {
            return Err(SettingsError::Invalid(format!(
                "la pantalla no puede esperar más de {MAX_FACE_SCREEN_OFF_MINUTES} minutos para apagarse"
            )));
        }
        if !FACE_BRIGHTNESS_PERCENT_RANGE.contains(&self.face_brightness_percent) {
            return Err(SettingsError::Invalid(format!(
                "el brillo de la pantalla debe estar entre {} y {} %",
                FACE_BRIGHTNESS_PERCENT_RANGE.start(),
                FACE_BRIGHTNESS_PERCENT_RANGE.end()
            )));
        }
        if self.alert_cooldown_minutes > MAX_ALERT_COOLDOWN_MINUTES {
            return Err(SettingsError::Invalid(format!(
                "el intervalo entre avisos no puede superar {MAX_ALERT_COOLDOWN_MINUTES} minutos"
            )));
        }
        for (id, camera) in &self.cameras {
            if !is_camera_id(id) {
                return Err(SettingsError::Invalid(format!("no existe la cámara «{id}»")));
            }
            if let Some(name) = &camera.name {
                if name.chars().count() > MAX_CAMERA_NAME_CHARS || name.chars().any(char::is_control) {
                    return Err(SettingsError::Invalid(format!(
                        "el nombre de la cámara debe tener como mucho {MAX_CAMERA_NAME_CHARS} caracteres, sin saltos de línea"
                    )));
                }
            }
            if camera.speaker_volume_percent.is_some_and(|percent| percent > 100) {
                return Err(SettingsError::Invalid(
                    "el volumen del altavoz de la cámara va de 0 a 100 %".into(),
                ));
            }
            if camera.detect_position_percent.is_some_and(|percent| percent > 100) {
                return Err(SettingsError::Invalid(
                    "la zona del detector va de 0 (izquierda) a 100 (derecha)".into(),
                ));
            }
            if camera
                .cat_min_confidence_percent
                .is_some_and(|percent| !CAT_CONFIDENCE_PERCENT_RANGE.contains(&percent))
            {
                return Err(SettingsError::Invalid(format!(
                    "la confianza mínima debe estar entre {} y {} %",
                    CAT_CONFIDENCE_PERCENT_RANGE.start(),
                    CAT_CONFIDENCE_PERCENT_RANGE.end()
                )));
            }
        }
        Ok(())
    }

    /// Return a copy with `patch` applied (no validation).
    pub fn with_patch(&self, patch: &SettingsPatch) -> Self {
        let mut next = self.clone();
        if let Some(value) = patch.cat_detection {
            next.cat_detection = value;
        }
        if let Some(value) = patch.cat_min_confidence_percent {
            next.cat_min_confidence_percent = value;
        }
        if let Some(value) = patch.ignore_cats_on_person {
            next.ignore_cats_on_person = value;
        }
        if let Some(value) = patch.cat_alerts {
            next.cat_alerts = value;
        }
        if let Some(value) = patch.alert_schedule {
            next.alert_schedule = value;
        }
        if let Some(value) = patch.alert_cooldown_minutes {
            next.alert_cooldown_minutes = value;
        }
        if let Some(value) = patch.confirm_chime {
            next.confirm_chime = value;
        }
        if let Some(value) = patch.health_alerts {
            next.health_alerts = value;
        }
        if let Some(value) = patch.face_sleep {
            next.face_sleep = value;
        }
        if let Some(value) = patch.face_screen_off_minutes {
            next.face_screen_off_minutes = value;
        }
        if let Some(value) = patch.face_subtitles {
            next.face_subtitles = value;
        }
        if let Some(value) = patch.face_brightness_percent {
            next.face_brightness_percent = value;
        }
        for (id, camera_patch) in patch.cameras.iter().flatten() {
            let mut camera = next.camera(id);
            if let Some(value) = &camera_patch.name {
                camera.name = value
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string);
            }
            if let Some(value) = camera_patch.cat_detection {
                camera.cat_detection = value;
            }
            if let Some(value) = camera_patch.cat_alerts {
                camera.cat_alerts = value;
            }
            if let Some(value) = camera_patch.cat_min_confidence_percent {
                camera.cat_min_confidence_percent = value;
            }
            if let Some(value) = camera_patch.litter_box {
                // Motion that only followed the litter-box mark keeps going
                // when the mark is taken away: unmarking the camera must not
                // silently stop recording what moves in front of it.
                if camera.litter_box && !value && camera.motion_detection.is_none() {
                    camera.motion_detection = Some(true);
                }
                camera.litter_box = value;
            }
            if let Some(value) = camera_patch.detect_position_percent {
                camera.detect_position_percent = value.filter(|percent| *percent != DETECT_POSITION_CENTRE);
            }
            if let Some(value) = camera_patch.motion_detection {
                camera.motion_detection = value;
            }
            if let Some(value) = camera_patch.speaker_volume_percent {
                camera.speaker_volume_percent = value.filter(|percent| *percent != SPEAKER_VOLUME_ORIGINAL);
            }
            if camera == CameraSettings::default() {
                next.cameras.remove(id);
            } else {
                next.cameras.insert(id.clone(), camera);
            }
        }
        next
    }
}

/// Partial update: only the fields present are changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    pub cat_detection: Option<bool>,
    pub cat_min_confidence_percent: Option<u8>,
    pub ignore_cats_on_person: Option<bool>,
    pub cat_alerts: Option<bool>,
    pub alert_schedule: Option<AlertSchedule>,
    pub alert_cooldown_minutes: Option<u32>,
    pub confirm_chime: Option<bool>,
    /// New health alerts switch.
    pub health_alerts: Option<bool>,
    pub face_sleep: Option<AlertSchedule>,
    pub face_screen_off_minutes: Option<u32>,
    pub face_subtitles: Option<bool>,
    pub face_brightness_percent: Option<u8>,
    /// Changes to some cameras' overrides, keyed by camera id.
    pub cameras: Option<BTreeMap<String, CameraSettingsPatch>>,
}

/// Outcome of [`alert_decision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertDecision {
    /// Deliver the alert.
    Send,
    /// Alerts are switched off, in general or for this camera.
    Disabled,
    /// Current time is outside the configured window.
    OutsideSchedule,
    /// A previous alert was sent less than the cooldown ago.
    Cooldown,
}

/// Decide whether a cat alert from camera `camera_id` should be delivered.
///
/// `since_last_sent` is the time elapsed since the last alert that was
/// actually delivered (`None` if none yet). Suppressed alerts do not reset
/// the cooldown.
pub fn alert_decision(
    settings: &RuntimeSettings,
    camera_id: &str,
    local_time: NaiveTime,
    since_last_sent: Option<Duration>,
) -> AlertDecision {
    if !settings.cat_alerts_for(camera_id) {
        return AlertDecision::Disabled;
    }
    if !settings.alert_schedule.allows(local_time) {
        return AlertDecision::OutsideSchedule;
    }
    let cooldown = Duration::from_secs(u64::from(settings.alert_cooldown_minutes) * 60);
    if since_last_sent.is_some_and(|elapsed| elapsed < cooldown) {
        return AlertDecision::Cooldown;
    }
    AlertDecision::Send
}

/// Owner of the current settings: validates, persists and broadcasts them.
pub struct SettingsStore {
    path: PathBuf,
    tx: watch::Sender<RuntimeSettings>,
    /// Serializes read-modify-write cycles so concurrent updates from the
    /// web and Telegram cannot lose each other's changes.
    update_lock: Mutex<()>,
}

impl SettingsStore {
    /// Load from `$BMO_SETTINGS_PATH` or `data/settings.json`.
    pub fn load_default() -> Self {
        let path = std::env::var_os("BMO_SETTINGS_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_SETTINGS_PATH));
        Self::load(path)
    }

    /// Load settings from `path`. A missing file yields defaults; an
    /// unreadable or invalid one is logged and also yields defaults (the
    /// file is left untouched until the next successful update).
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let settings = match read_settings(&path) {
            Ok(Some(settings)) => {
                tracing::info!(path = %path.display(), ?settings, "runtime settings loaded");
                settings
            }
            Ok(None) => {
                tracing::info!(path = %path.display(), "no runtime settings file; using defaults");
                RuntimeSettings::default()
            }
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "ignoring unreadable runtime settings; using defaults"
                );
                RuntimeSettings::default()
            }
        };
        let (tx, _) = watch::channel(settings);
        Self {
            path,
            tx,
            update_lock: Mutex::new(()),
        }
    }

    /// Snapshot of the current settings.
    pub fn current(&self) -> RuntimeSettings {
        self.tx.borrow().clone()
    }

    /// Receiver that observes every accepted change.
    pub fn subscribe(&self) -> watch::Receiver<RuntimeSettings> {
        self.tx.subscribe()
    }

    /// Validate and apply `patch`, persist the result, then broadcast it.
    /// On any error nothing changes, neither in memory nor on disk.
    pub async fn update(&self, patch: &SettingsPatch) -> Result<RuntimeSettings, SettingsError> {
        let _guard = self.update_lock.lock().await;
        let next = self.current().with_patch(patch);
        next.validate()?;
        write_settings_atomically(&self.path, &next).await?;
        self.tx.send_replace(next.clone());
        tracing::info!(?next, "runtime settings updated");
        Ok(next)
    }
}

fn read_settings(path: &Path) -> Result<Option<RuntimeSettings>, SettingsError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.len() > MAX_SETTINGS_BYTES {
        return Err(SettingsError::Invalid(format!(
            "settings file is larger than {MAX_SETTINGS_BYTES} bytes"
        )));
    }
    let bytes = std::fs::read(path)?;
    let settings: RuntimeSettings = serde_json::from_slice(&bytes)?;
    settings.validate()?;
    Ok(Some(settings))
}

async fn write_settings_atomically(
    path: &Path,
    settings: &RuntimeSettings,
) -> Result<(), SettingsError> {
    let mut bytes = serde_json::to_vec_pretty(settings)?;
    bytes.push(b'\n');
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}

/// `HH:MM` (de)serialization for [`NaiveTime`].
mod hhmm {
    use chrono::NaiveTime;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(time: &NaiveTime, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&time.format("%H:%M").to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<NaiveTime, D::Error> {
        let value = String::deserialize(deserializer)?;
        super::parse_hhmm(&value)
            .ok_or_else(|| D::Error::custom(format!("hora inválida «{value}», usa HH:MM")))
    }
}

/// Parse `H:MM` / `HH:MM` (24 h). Also accepts a bare hour (`9`, `23`).
pub fn parse_hhmm(value: &str) -> Option<NaiveTime> {
    let value = value.trim();
    let (hours, minutes) = match value.split_once(':') {
        Some((hours, minutes)) => (hours, minutes),
        None => (value, "0"),
    };
    let hours: u32 = hours.parse().ok()?;
    let minutes: u32 = minutes.parse().ok()?;
    NaiveTime::from_hms_opt(hours, minutes, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(hours: u32, minutes: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hours, minutes, 0).expect("valid test time")
    }

    fn window(start: NaiveTime, end: NaiveTime) -> AlertSchedule {
        AlertSchedule {
            enabled: true,
            start,
            end,
        }
    }

    #[test]
    fn disabled_schedule_allows_any_time() {
        let schedule = AlertSchedule {
            enabled: false,
            ..window(t(9, 0), t(10, 0))
        };
        assert!(schedule.allows(t(3, 0)));
    }

    #[test]
    fn daytime_window_is_start_inclusive_end_exclusive() {
        let schedule = window(t(9, 0), t(23, 0));
        assert!(!schedule.allows(t(8, 59)));
        assert!(schedule.allows(t(9, 0)));
        assert!(schedule.allows(t(22, 59)));
        assert!(!schedule.allows(t(23, 0)));
    }

    #[test]
    fn overnight_window_wraps_past_midnight() {
        let schedule = window(t(22, 0), t(7, 0));
        assert!(schedule.allows(t(23, 30)));
        assert!(schedule.allows(t(0, 0)));
        assert!(schedule.allows(t(6, 59)));
        assert!(!schedule.allows(t(7, 0)));
        assert!(!schedule.allows(t(12, 0)));
    }

    #[test]
    fn enabled_schedule_with_equal_bounds_is_rejected() {
        let settings = RuntimeSettings {
            alert_schedule: window(t(9, 0), t(9, 0)),
            ..RuntimeSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn face_settings_default_to_a_night_window_and_validate() {
        let defaults = RuntimeSettings::default();
        assert!(defaults.face_sleep.enabled && defaults.face_sleep.allows(t(2, 0)));
        assert!(!defaults.face_sleep.allows(t(12, 0)) || !defaults.face_sleep.enabled);
        assert!(defaults.face_subtitles);
        let bad = RuntimeSettings {
            face_sleep: window(t(1, 0), t(1, 0)),
            ..RuntimeSettings::default()
        };
        assert!(bad.validate().is_err());
        let bad = RuntimeSettings {
            face_screen_off_minutes: 999,
            ..RuntimeSettings::default()
        };
        assert!(bad.validate().is_err());
        // Old settings files without the face fields still load.
        let old: RuntimeSettings =
            serde_json::from_str(r#"{"confirm_chime":false}"#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(old.face_screen_off_minutes, 10);
        assert_eq!(old.face_brightness_percent, 100);
        for percent in [0, 9, 101] {
            let bad = RuntimeSettings {
                face_brightness_percent: percent,
                ..RuntimeSettings::default()
            };
            assert!(bad.validate().is_err(), "{percent} %");
        }
    }

    #[test]
    fn cat_confidence_outside_range_is_rejected() {
        for percent in [0, 9, 96, 100] {
            let settings = RuntimeSettings {
                cat_min_confidence_percent: percent,
                ..RuntimeSettings::default()
            };
            assert!(settings.validate().is_err(), "{percent} % accepted");
        }
        let settings = RuntimeSettings {
            cat_min_confidence_percent: 60,
            ..RuntimeSettings::default()
        };
        assert!(settings.validate().is_ok());
        assert!((settings.cat_min_confidence() - 0.6).abs() < f32::EPSILON);
    }

    #[test]
    fn older_settings_files_get_the_new_detection_defaults() {
        let settings: RuntimeSettings =
            serde_json::from_str(r#"{"cat_detection":true,"alert_cooldown_minutes":10}"#)
                .expect("valid settings json");
        assert_eq!(settings.cat_min_confidence_percent, 60);
        assert!(settings.ignore_cats_on_person);
        assert_eq!(settings.alert_cooldown_minutes, 10);
        assert!(
            settings.confirm_chime,
            "the chime is on unless switched off"
        );
    }

    #[test]
    fn cooldown_above_one_day_is_rejected() {
        let settings = RuntimeSettings {
            alert_cooldown_minutes: MAX_ALERT_COOLDOWN_MINUTES + 1,
            ..RuntimeSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn alert_decision_respects_toggle_schedule_and_cooldown() {
        let mut settings = RuntimeSettings {
            alert_schedule: window(t(9, 0), t(23, 0)),
            alert_cooldown_minutes: 10,
            ..RuntimeSettings::default()
        };
        let noon = t(12, 0);
        assert_eq!(alert_decision(&settings, "main", noon, None), AlertDecision::Send);
        assert_eq!(
            alert_decision(&settings, "main", noon, Some(Duration::from_secs(9 * 60))),
            AlertDecision::Cooldown
        );
        assert_eq!(
            alert_decision(&settings, "main", noon, Some(Duration::from_secs(10 * 60))),
            AlertDecision::Send
        );
        assert_eq!(
            alert_decision(&settings, "main", t(3, 0), None),
            AlertDecision::OutsideSchedule
        );
        settings.cat_alerts = false;
        assert_eq!(
            alert_decision(&settings, "main", noon, None),
            AlertDecision::Disabled
        );
    }

    #[test]
    fn zero_cooldown_never_suppresses() {
        let settings = RuntimeSettings::default();
        assert_eq!(
            alert_decision(&settings, "main", t(12, 0), Some(Duration::ZERO)),
            AlertDecision::Send
        );
    }

    #[test]
    fn json_uses_hhmm_and_fills_missing_fields_with_defaults() {
        let settings: RuntimeSettings =
            serde_json::from_str(r#"{"cat_alerts":false,"alert_schedule":{"enabled":true,"start":"22:30","end":"7:00"}}"#)
                .expect("valid settings json");
        assert!(settings.cat_detection);
        assert!(!settings.cat_alerts);
        assert_eq!(settings.alert_schedule.start, t(22, 30));
        assert_eq!(settings.alert_schedule.end, t(7, 0));
        let encoded = serde_json::to_string(&settings).expect("encodable");
        assert!(encoded.contains(r#""start":"22:30""#));
        assert!(encoded.contains(r#""end":"07:00""#));
    }

    fn camera_patch(json: &str) -> SettingsPatch {
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"))
    }

    #[test]
    fn camera_switches_need_the_general_one_too() {
        let settings = RuntimeSettings::default()
            .with_patch(&camera_patch(r#"{"cameras":{"main":{"cat_detection":false}}}"#));
        assert!(!settings.cat_detection_for("main"));
        assert!(settings.cat_detection_for("cam2"), "cameras without overrides detect");
        assert!(settings.cat_alerts_for("main"), "alerts are a separate switch");
        let off = RuntimeSettings {
            cat_detection: false,
            ..settings.clone()
        };
        assert!(!off.cat_detection_for("cam2"), "the general switch is the master");
    }

    #[test]
    fn camera_alerts_gate_the_alert_decision() {
        let settings = RuntimeSettings::default()
            .with_patch(&camera_patch(r#"{"cameras":{"cam2":{"cat_alerts":false}}}"#));
        assert_eq!(
            alert_decision(&settings, "cam2", t(12, 0), None),
            AlertDecision::Disabled
        );
        assert_eq!(alert_decision(&settings, "main", t(12, 0), None), AlertDecision::Send);
    }

    #[test]
    fn camera_confidence_overrides_and_null_restores_the_general_one() {
        let settings = RuntimeSettings::default()
            .with_patch(&camera_patch(r#"{"cameras":{"cam2":{"cat_min_confidence_percent":40}}}"#));
        assert!(settings.validate().is_ok());
        assert!((settings.cat_min_confidence_for("cam2") - 0.4).abs() < f32::EPSILON);
        assert!((settings.cat_min_confidence_for("main") - 0.6).abs() < f32::EPSILON);
        let restored = settings
            .with_patch(&camera_patch(r#"{"cameras":{"cam2":{"cat_min_confidence_percent":null}}}"#));
        assert!(restored.cameras.is_empty(), "defaults are not stored");

        let placed = settings.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"detect_position_percent":20}}}"#));
        assert!((placed.detect_position_for("cam2") - 0.2).abs() < f32::EPSILON);
        assert!((placed.detect_position_for("main") - 0.5).abs() < f32::EPSILON);
        assert!(settings
            .with_patch(&camera_patch(r#"{"cameras":{"cam2":{"detect_position_percent":101}}}"#))
            .validate()
            .is_err());
        let centred = placed.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"detect_position_percent":50}}}"#));
        assert_eq!(centred.cameras.get("cam2").and_then(|c| c.detect_position_percent), None);

        assert_eq!(settings.speaker_volume_for("cam2"), SPEAKER_VOLUME_ORIGINAL);
        let loud = settings.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"speaker_volume_percent":80}}}"#));
        assert!(loud.validate().is_ok());
        assert_eq!(loud.speaker_volume_for("cam2"), 80);
        assert!(settings
            .with_patch(&camera_patch(r#"{"cameras":{"cam2":{"speaker_volume_percent":101}}}"#))
            .validate()
            .is_err());
        let back = loud.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"speaker_volume_percent":50}}}"#));
        assert_eq!(back.cameras.get("cam2").and_then(|c| c.speaker_volume_percent), None);

        assert!(!settings.motion_detection_for("cam2"));
        let litter = settings.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"litter_box":true}}}"#));
        assert!(litter.motion_detection_for("cam2") && !litter.motion_detection_for("main"));
        let off = litter.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"motion_detection":false}}}"#));
        assert!(!off.motion_detection_for("cam2"));
        let unmarked = litter.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"litter_box":false}}}"#));
        assert!(unmarked.motion_detection_for("cam2"), "unmarking keeps motion on");
        let unmarked_off = off.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"litter_box":false}}}"#));
        assert!(!unmarked_off.motion_detection_for("cam2"), "an explicit switch is kept");
        let on = settings.with_patch(&camera_patch(r#"{"cameras":{"main":{"motion_detection":true}}}"#));
        assert!(on.motion_detection_for("main"));

        let renamed = settings.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"name":"  Cagódromo "}}}"#));
        assert_eq!(renamed.camera_name("cam2"), Some("Cagódromo"));
        assert_eq!(renamed.camera_name("main"), None);
        for reset in [r#"{"cameras":{"cam2":{"name":null}}}"#, r#"{"cameras":{"cam2":{"name":"  "}}}"#] {
            assert_eq!(renamed.with_patch(&camera_patch(reset)).camera_name("cam2"), None, "{reset}");
        }
        let long = format!(r#"{{"cameras":{{"cam2":{{"name":"{}"}}}}}}"#, "x".repeat(MAX_CAMERA_NAME_CHARS + 1));
        assert!(settings.with_patch(&camera_patch(&long)).validate().is_err());
        // An absent field leaves the override alone.
        let kept = settings.with_patch(&camera_patch(r#"{"cameras":{"cam2":{"cat_alerts":true}}}"#));
        assert_eq!(kept.camera("cam2").cat_min_confidence_percent, Some(40));
    }

    #[test]
    fn invalid_camera_ids_and_confidences_are_rejected() {
        for id in ["garaje", "cam1", "cam10", "cam02", "cam+2", ""] {
            let settings = RuntimeSettings::default().with_patch(&camera_patch(&format!(
                r#"{{"cameras":{{"{id}":{{"cat_detection":false}}}}}}"#
            )));
            assert!(settings.validate().is_err(), "{id:?} accepted");
        }
        let settings = RuntimeSettings::default()
            .with_patch(&camera_patch(r#"{"cameras":{"cam9":{"cat_min_confidence_percent":5}}}"#));
        assert!(settings.validate().is_err());
        assert!(
            serde_json::from_str::<SettingsPatch>(r#"{"cameras":{"main":{"vision":false}}}"#).is_err()
        );
    }

    #[test]
    fn patch_rejects_unknown_fields() {
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"cat_alert":true}"#).is_err());
    }

    #[test]
    fn parse_hhmm_accepts_bare_hours_and_rejects_garbage() {
        assert_eq!(parse_hhmm("9"), Some(t(9, 0)));
        assert_eq!(parse_hhmm(" 07:05 "), Some(t(7, 5)));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("9:60"), None);
        assert_eq!(parse_hhmm("nueve"), None);
    }

    #[tokio::test]
    async fn store_persists_updates_and_reloads_them() {
        let dir = std::env::temp_dir().join(format!("bmo-settings-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("settings.json");
        let store = SettingsStore::load(&path);
        assert_eq!(store.current(), RuntimeSettings::default());
        let mut rx = store.subscribe();

        let patch = SettingsPatch {
            cat_alerts: Some(false),
            alert_cooldown_minutes: Some(15),
            ..SettingsPatch::default()
        };
        let updated = store.update(&patch).await.expect("valid update");
        assert!(!updated.cat_alerts);
        assert!(rx.has_changed().expect("sender alive"));
        assert_eq!(rx.borrow_and_update().alert_cooldown_minutes, 15);

        let reloaded = SettingsStore::load(&path);
        assert_eq!(reloaded.current(), updated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn store_rejects_invalid_update_without_side_effects() {
        let dir = std::env::temp_dir().join(format!("bmo-settings-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("settings.json");
        let store = SettingsStore::load(&path);
        let patch = SettingsPatch {
            alert_cooldown_minutes: Some(MAX_ALERT_COOLDOWN_MINUTES + 1),
            ..SettingsPatch::default()
        };
        assert!(store.update(&patch).await.is_err());
        assert_eq!(store.current(), RuntimeSettings::default());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
