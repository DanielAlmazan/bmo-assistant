//! The cameras BMO watches and where each one's files live.
//!
//! The main camera is the CSI one, owned by `bmo-camera.service`
//! (`scripts/bmo_camera_recorder.sh`): HLS in `data/live`, hourly MP4s in
//! `BMO_RECORDINGS_DIR` and a video-only MPEG-TS relay on UDP port 5600.
//!
//! Extra cameras are RTSP cameras (a YI Home flashed with yi-hack in this
//! house), each recorded by its own `scripts/bmo_camera_recorder_rtsp.sh`
//! service (`bmo-camera-yi.service` for the first one) into its own folders
//! and UDP port, so none collide. They are configured only through
//! environment variables (loaded from `.env`), numbered from 2 up to
//! [`MAX_CAMERAS`]; camera `N` exists only when `BMO_CAMERA<N>_ENABLED` is set:
//!
//! | Variable | Default for camera 2 | Default for camera N ≥ 3 |
//! |---|---|---|
//! | `BMO_CAMERA<N>_ENABLED` | off (`1`/`true`/`yes`/`on`/`sí`) | off |
//! | `BMO_CAMERA<N>_NAME` | `Yi` | `Cámara N` |
//! | `BMO_CAMERA<N>_LIVE_DIR` | `data/live_yi` | `data/live_camN` |
//! | `BMO_CAMERA<N>_RECORDINGS_DIR` | `data/recordings_yi` | `data/recordings_camN` |
//! | `BMO_CAMERA<N>_EVENT_DIR` | the recordings folder | the recordings folder |
//! | `BMO_CAMERA<N>_UDP_PORT` | `5601` | `5599 + N` |
//! | `BMO_CAMERA<N>_VISION` | on (cat detection) | on |
//! | `BMO_CAMERA<N>_SPEAKER_URL` | none | none |
//!
//! `BMO_CAMERA_NAME` (default `Principal`) names the main camera.
//!
//! `BMO_CAMERA<N>_SPEAKER_URL` is the camera's own speaker for the
//! walkie-talkie: an HTTP endpoint that takes raw 16 kHz mono PCM, such as
//! yi-hack's `http://<camera>/cgi-bin/speaker.sh` (append `?vol=2` to
//! double its gain). Without it the camera has no walkie-talkie; the main
//! camera always talks through BMO's own speaker.

use std::collections::HashSet;
use std::path::PathBuf;

/// Identifier of the main (CSI) camera in URLs (`?camera=main`).
pub const MAIN_ID: &str = "main";
/// UDP port of the main camera's MPEG-TS relay.
pub const MAIN_UDP_PORT: u16 = 5600;
/// Highest camera number read from the environment.
pub const MAX_CAMERAS: u16 = 9;

/// One camera and the folders its recorder writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    /// Stable identifier used in URLs: [`MAIN_ID`], `cam2`, `cam3`…
    pub id: String,
    /// Human-readable name shown to users.
    pub name: String,
    /// Folder of the recorder's own short HLS playlist, now only a heartbeat
    /// (the live view is served from the archive).
    pub live_dir: PathBuf,
    /// Root of the recording archive: HLS segments under `<date>/<HH>/`
    /// (see [`crate::archive`]), plus MP4 blocks left by the old hourly
    /// recorder until they expire.
    pub archive_root: PathBuf,
    /// Folder holding this camera's `cat-events.json`.
    pub event_root: PathBuf,
    /// Local UDP port of the recorder's video relay, read by vision.
    pub udp_port: u16,
    /// Whether cat detection should run on this camera.
    pub vision: bool,
    /// The camera's own speaker endpoint for the walkie-talkie, if any.
    pub speaker_url: Option<String>,
}

/// Every camera configured for this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cameras {
    /// The CSI camera, always present.
    pub main: Camera,
    /// The extra RTSP cameras, in number order.
    pub extra: Vec<Camera>,
}

impl Cameras {
    /// Read the configuration from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Build the configuration from any variable lookup (tests use a map).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let value = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let main = Camera {
            id: MAIN_ID.to_string(),
            name: value("BMO_CAMERA_NAME").unwrap_or_else(|| "Principal".to_string()),
            live_dir: PathBuf::from("data/live"),
            archive_root: crate::recording::archive_root(),
            event_root: crate::recording::event_root(),
            udp_port: MAIN_UDP_PORT,
            vision: true,
            speaker_url: None,
        };
        let mut ports = HashSet::from([MAIN_UDP_PORT]);
        let mut extra = Vec::new();
        for number in 2..=MAX_CAMERAS {
            let var = |field: &str| value(&format!("BMO_CAMERA{number}_{field}"));
            if !var("ENABLED").is_some_and(|flag| parse_flag(&flag)) {
                continue;
            }
            let (default_name, default_live, default_archive) = if number == 2 {
                ("Yi".to_string(), "data/live_yi".to_string(), "data/recordings_yi".to_string())
            } else {
                (
                    format!("Cámara {number}"),
                    format!("data/live_cam{number}"),
                    format!("data/recordings_cam{number}"),
                )
            };
            let default_port = MAIN_UDP_PORT - 1 + number;
            let udp_port = match var("UDP_PORT") {
                Some(raw) => match raw.parse::<u16>() {
                    Ok(port) if port != 0 => port,
                    _ => {
                        tracing::warn!(camera = number, value = raw, "invalid camera UDP port; using default");
                        default_port
                    }
                },
                None => default_port,
            };
            if !ports.insert(udp_port) {
                tracing::warn!(
                    camera = number,
                    udp_port,
                    "camera UDP port already used by another camera; camera ignored"
                );
                continue;
            }
            let archive_root = var("RECORDINGS_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(default_archive));
            extra.push(Camera {
                id: format!("cam{number}"),
                name: var("NAME").unwrap_or(default_name),
                live_dir: var("LIVE_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(default_live)),
                event_root: var("EVENT_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| archive_root.clone()),
                archive_root,
                udp_port,
                vision: var("VISION").is_none_or(|flag| parse_flag(&flag)),
                speaker_url: var("SPEAKER_URL").filter(|url| {
                    let valid = url.starts_with("http://") || url.starts_with("https://");
                    if !valid {
                        tracing::warn!(camera = number, "camera speaker URL is not http(s); ignored");
                    }
                    valid
                }),
            });
        }
        Self { main, extra }
    }

    /// The camera with this id; `None` (no `?camera=`) means the main one.
    pub fn get(&self, id: Option<&str>) -> Option<&Camera> {
        match id {
            None | Some("") | Some(MAIN_ID) => Some(&self.main),
            Some(other) => self.extra.iter().find(|camera| camera.id == other),
        }
    }

    /// All configured cameras, main first.
    pub fn all(&self) -> impl Iterator<Item = &Camera> {
        std::iter::once(&self.main).chain(self.extra.iter())
    }

    /// True when more than one camera is configured, so alerts and pages
    /// should say which camera they are about.
    #[cfg_attr(not(feature = "hailo-vision"), allow(dead_code))]
    pub fn several(&self) -> bool {
        !self.extra.is_empty()
    }
}

fn parse_flag(value: &str) -> bool {
    matches!(
        value.to_lowercase().as_str(),
        "1" | "true" | "yes" | "on" | "si" | "sí"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cameras(vars: &[(&str, &str)]) -> Cameras {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Cameras::from_lookup(|name| map.get(name).cloned())
    }

    #[test]
    fn extra_cameras_are_off_by_default() {
        let cameras = cameras(&[]);
        assert!(cameras.extra.is_empty());
        assert!(!cameras.several());
        assert_eq!(cameras.main.udp_port, MAIN_UDP_PORT);
        assert_eq!(cameras.all().count(), 1);
        assert!(cameras.get(Some("cam2")).is_none());
    }

    #[test]
    fn camera_two_defaults_to_the_yi_folders_and_port() {
        let cameras = cameras(&[("BMO_CAMERA2_ENABLED", "1")]);
        let yi = &cameras.extra[0];
        assert_eq!(yi.id, "cam2");
        assert_eq!(yi.name, "Yi");
        assert_eq!(yi.live_dir, PathBuf::from("data/live_yi"));
        assert_eq!(yi.archive_root, PathBuf::from("data/recordings_yi"));
        assert_eq!(yi.event_root, yi.archive_root);
        assert_eq!(yi.udp_port, 5601);
        assert!(yi.vision);
        assert_eq!(yi.speaker_url, None);
        assert_eq!(cameras.main.speaker_url, None);
        assert_ne!(yi.live_dir, cameras.main.live_dir);
        assert_ne!(yi.archive_root, cameras.main.archive_root);
    }

    #[test]
    fn more_cameras_get_their_own_defaults_in_order() {
        let cameras = cameras(&[
            ("BMO_CAMERA4_ENABLED", "sí"),
            ("BMO_CAMERA2_ENABLED", "1"),
            ("BMO_CAMERA4_NAME", "Garaje"),
        ]);
        let ids: Vec<&str> = cameras.all().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["main", "cam2", "cam4"]);
        let garage = &cameras.extra[1];
        assert_eq!(garage.name, "Garaje");
        assert_eq!(garage.udp_port, 5603);
        assert_eq!(garage.live_dir, PathBuf::from("data/live_cam4"));
        assert_eq!(garage.archive_root, PathBuf::from("data/recordings_cam4"));
    }

    #[test]
    fn overrides_and_port_clashes() {
        let cameras = cameras(&[
            ("BMO_CAMERA2_ENABLED", "true"),
            ("BMO_CAMERA2_NAME", "Pasillo"),
            ("BMO_CAMERA2_VISION", "0"),
            ("BMO_CAMERA3_ENABLED", "1"),
            // Same relay as the main camera: both would read one stream.
            ("BMO_CAMERA3_UDP_PORT", "5600"),
            ("BMO_CAMERA_NAME", "Salón"),
        ]);
        assert_eq!(cameras.extra.len(), 1);
        assert_eq!(cameras.extra[0].name, "Pasillo");
        assert!(!cameras.extra[0].vision);
        assert_eq!(cameras.main.name, "Salón");
    }

    #[test]
    fn lookup_by_id() {
        let cameras = cameras(&[("BMO_CAMERA2_ENABLED", "on")]);
        assert_eq!(cameras.get(None).map(|c| c.id.as_str()), Some(MAIN_ID));
        assert_eq!(cameras.get(Some(MAIN_ID)).map(|c| c.id.as_str()), Some(MAIN_ID));
        assert_eq!(cameras.get(Some("cam2")).map(|c| c.id.as_str()), Some("cam2"));
        assert!(cameras.get(Some("garaje")).is_none());
    }

    #[test]
    fn speaker_url_must_be_http() {
        let url = "http://192.0.2.50/cgi-bin/speaker.sh?vol=2";
        let cameras = cameras(&[
            ("BMO_CAMERA2_ENABLED", "1"),
            ("BMO_CAMERA2_SPEAKER_URL", url),
            ("BMO_CAMERA3_ENABLED", "1"),
            ("BMO_CAMERA3_SPEAKER_URL", "/cgi-bin/speaker.sh"),
        ]);
        assert_eq!(cameras.extra[0].speaker_url.as_deref(), Some(url));
        assert_eq!(cameras.extra[1].speaker_url, None);
    }

    #[test]
    fn disabled_flag_values() {
        for flag in ["0", "false", "no", "off", ""] {
            assert!(cameras(&[("BMO_CAMERA2_ENABLED", flag)]).extra.is_empty(), "{flag}");
        }
    }
}
