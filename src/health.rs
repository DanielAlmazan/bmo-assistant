//! Health watchdog: tells the Telegram alert chats when part of BMO stops
//! working, and again when it comes back.
//!
//! Every [`CHECK_INTERVAL`] it probes each camera (the archive must have a
//! segment newer than [`CAMERA_STALE`]), the Piper sidecar (`/health`), the
//! Matter server connection (when Matter is configured) and the free disk
//! space of `data/` (`BMO_HEALTH_MIN_FREE_GB`, 5 by default). A problem is
//! reported once it has failed [`GRACE_CHECKS`] probes in a row, so a
//! restart doesn't page anyone, and its recovery once. The `health_alerts`
//! setting silences the messages (the probes keep running and logging).

use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};

use crate::state::AppState;

/// Time between two rounds of probes.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// A camera whose newest segment is older than this is down.
pub const CAMERA_STALE: chrono::Duration = chrono::Duration::minutes(3);
/// Failed probes in a row before a problem is reported.
pub const GRACE_CHECKS: u32 = 2;
/// Environment variable with the minimum free space of `data/`, in GB.
pub const MIN_FREE_GB_ENV: &str = "BMO_HEALTH_MIN_FREE_GB";
const DEFAULT_MIN_FREE_GB: f64 = 5.0;

/// The result of one probe.
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    /// Stable identity of what was probed (`camera:main`, `tts`…).
    pub key: String,
    /// What it is, for the recovery message («la cámara «Yi»»).
    pub subject: String,
    /// The problem in a sentence, or `None` when it works.
    pub problem: Option<String>,
}

#[derive(Debug, Default)]
struct Track {
    failures: u32,
    reported: bool,
}

/// Turns rounds of probes into the messages worth sending.
#[derive(Debug, Default)]
pub struct Watch {
    tracks: HashMap<String, Track>,
}

impl Watch {
    /// Record a round of probes and return the messages it causes: a
    /// problem the round it reaches [`GRACE_CHECKS`] failures, a recovery
    /// the first good probe after a reported problem.
    pub fn observe(&mut self, probes: &[Probe]) -> Vec<String> {
        let mut messages = Vec::new();
        for probe in probes {
            let track = self.tracks.entry(probe.key.clone()).or_default();
            match &probe.problem {
                Some(problem) => {
                    track.failures += 1;
                    if track.failures >= GRACE_CHECKS && !track.reported {
                        track.reported = true;
                        messages.push(format!("⚠️ {problem}"));
                    }
                }
                None => {
                    if track.reported {
                        messages.push(format!(
                            "✅ {} vuelve a funcionar.",
                            capitalise(&probe.subject)
                        ));
                    }
                    *track = Track::default();
                }
            }
        }
        messages
    }
}

/// Probe of a camera from its newest archived segment end (`None`: none).
pub fn camera_probe(
    id: &str,
    name: &str,
    newest: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Probe {
    let problem = match newest {
        Some(end) if now - end <= CAMERA_STALE => None,
        Some(end) => Some(format!(
            "La cámara «{name}» no graba desde las {}.",
            end.with_timezone(&chrono::Local).format("%H:%M")
        )),
        None => Some(format!("La cámara «{name}» no está grabando.")),
    };
    Probe {
        key: format!("camera:{id}"),
        subject: format!("la cámara «{name}»"),
        problem,
    }
}

/// Probe of the free space left for `data/`.
pub fn disk_probe(free_bytes: u64, min_free_gb: f64) -> Probe {
    let free_gb = free_bytes as f64 / 1e9;
    let problem = (free_gb < min_free_gb).then(|| {
        format!(
            "Queda poco disco: {free_gb:.1} GB libres (aviso por debajo de {min_free_gb:.0} GB). Las grabaciones y fotos podrían fallar."
        )
    });
    Probe {
        key: "disk".into(),
        subject: "el espacio en disco".into(),
        problem,
    }
}

/// Free bytes of the filesystem holding `path`, from `df -Pk`.
pub fn parse_df_free(output: &str) -> Option<u64> {
    let line = output.lines().nth(1)?;
    let available_kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(available_kb * 1024)
}

fn min_free_gb() -> f64 {
    std::env::var(MIN_FREE_GB_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(DEFAULT_MIN_FREE_GB)
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

async fn free_bytes(path: &Path) -> anyhow::Result<u64> {
    let output = tokio::process::Command::new("df")
        .arg("-Pk")
        .arg(path)
        .output()
        .await?;
    anyhow::ensure!(output.status.success(), "df failed: {}", output.status);
    parse_df_free(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| anyhow::anyhow!("unexpected df output"))
}

/// One round of probes over the running system.
async fn probe_all(state: &AppState) -> Vec<Probe> {
    let now = Utc::now();
    let mut probes = Vec::new();
    let settings = state.settings.current();
    for camera in state.cameras.all() {
        let root = camera.archive_root.clone();
        let since = now - CAMERA_STALE * 3;
        let newest = tokio::task::spawn_blocking(move || crate::archive::scan(&root, since, now))
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|segments| segments.iter().map(|segment| segment.end_ms()).max())
            .and_then(DateTime::<Utc>::from_timestamp_millis);
        let name = settings.camera_name(&camera.id).unwrap_or(&camera.name);
        probes.push(camera_probe(&camera.id, name, newest, now));
    }
    if let Some(tts) = state.tts.read().await.clone() {
        let problem = tts
            .check_health()
            .await
            .err()
            .map(|error| format!("La voz (Piper) no responde: {error}."));
        probes.push(Probe {
            key: "tts".into(),
            subject: "la voz (Piper)".into(),
            problem,
        });
    }
    let domotics = state.domotics.read().await.clone();
    if let Some(connected) = match domotics {
        Some(domotics) => domotics.matter_connected().await,
        None => None,
    } {
        let problem = (!connected)
            .then(|| "BMO ha perdido la conexión con el servidor Matter: no puede mover esos dispositivos.".to_string());
        probes.push(Probe {
            key: "matter".into(),
            subject: "la conexión con Matter".into(),
            problem,
        });
    }
    match free_bytes(Path::new("data")).await {
        Ok(free) => probes.push(disk_probe(free, min_free_gb())),
        Err(error) => tracing::warn!(%error, "could not read the free disk space"),
    }
    probes
}

/// A Telegram client for proactive messages (IPv4, like the bot), or
/// `None` without a token.
pub(crate) fn alert_bot(token: Option<String>) -> Option<teloxide::Bot> {
    let token = token.filter(|token| !token.is_empty())?;
    teloxide::net::default_reqwest_settings()
        .local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(|error| tracing::warn!(%error, "no Telegram client for proactive messages"))
        .ok()
        .map(|client| teloxide::Bot::with_client(token, client))
}

/// Probe forever and send what changes to the alert chats.
pub async fn run(state: Arc<AppState>, token: Option<String>) {
    let bot = alert_bot(token);
    let mut watch = Watch::default();
    let mut first_round = true;
    // Let the services settle after a restart before the first round.
    tokio::time::sleep(CHECK_INTERVAL).await;
    loop {
        let probes = probe_all(&state).await;
        for probe in probes.iter().filter(|probe| probe.problem.is_some()) {
            tracing::warn!(key = %probe.key, problem = ?probe.problem, "health probe failed");
        }
        if first_round {
            first_round = false;
            let keys: Vec<&str> = probes.iter().map(|probe| probe.key.as_str()).collect();
            tracing::info!(
                ?keys,
                failing = probes.iter().filter(|p| p.problem.is_some()).count(),
                "health watchdog running"
            );
        }
        let messages = watch.observe(&probes);
        if !messages.is_empty() && state.settings.current().health_alerts {
            if let Some(bot) = &bot {
                send(bot, &messages.join("\n")).await;
            }
        }
        tokio::time::sleep(CHECK_INTERVAL).await;
    }
}

/// Send `text` to every alert chat.
pub(crate) async fn send(bot: &teloxide::Bot, text: &str) {
    use teloxide::prelude::*;
    for &chat_id in crate::telegram::access::alert_chat_ids() {
        if let Err(error) = bot.send_message(ChatId(chat_id), text).await {
            tracing::warn!(%error, chat_id, "failed to send a health alert");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(key: &str, problem: Option<&str>) -> Probe {
        Probe {
            key: key.into(),
            subject: format!("el {key}"),
            problem: problem.map(str::to_string),
        }
    }

    #[test]
    fn reports_after_the_grace_and_recovers_once() {
        let mut watch = Watch::default();
        assert!(
            watch
                .observe(&[probe("tts", Some("La voz no responde."))])
                .is_empty()
        );
        assert_eq!(
            watch.observe(&[probe("tts", Some("La voz no responde."))]),
            ["⚠️ La voz no responde."]
        );
        assert!(
            watch
                .observe(&[probe("tts", Some("La voz no responde."))])
                .is_empty(),
            "only once"
        );
        assert_eq!(
            watch.observe(&[probe("tts", None)]),
            ["✅ El tts vuelve a funcionar."]
        );
        assert!(watch.observe(&[probe("tts", None)]).is_empty());
    }

    #[test]
    fn a_single_blip_says_nothing() {
        let mut watch = Watch::default();
        assert!(watch.observe(&[probe("disk", Some("x"))]).is_empty());
        assert!(watch.observe(&[probe("disk", None)]).is_empty());
        assert!(
            watch.observe(&[probe("disk", Some("x"))]).is_empty(),
            "the count starts again"
        );
    }

    #[test]
    fn camera_is_down_when_its_archive_is_stale() {
        let now = Utc::now();
        assert_eq!(
            camera_probe(
                "main",
                "Principal",
                Some(now - chrono::Duration::seconds(30)),
                now
            )
            .problem,
            None
        );
        assert!(camera_probe("main", "Principal", Some(now - chrono::Duration::minutes(10)), now)
            .problem
            .is_some_and(|problem| problem.starts_with("La cámara «Principal» no graba desde las ")));
        assert_eq!(
            camera_probe("cam2", "Yi", None, now).problem.as_deref(),
            Some("La cámara «Yi» no está grabando.")
        );
    }

    #[test]
    fn disk_and_df_parsing() {
        assert_eq!(disk_probe(20_000_000_000, 5.0).problem, None);
        assert!(
            disk_probe(3_000_000_000, 5.0)
                .problem
                .is_some_and(|p| p.contains("3.0 GB libres"))
        );
        let df = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/nvme0n1p2  245000000 100000000 132000000      44% /\n";
        assert_eq!(parse_df_free(df), Some(132_000_000 * 1024));
        assert_eq!(parse_df_free("garbage"), None);
    }
}
