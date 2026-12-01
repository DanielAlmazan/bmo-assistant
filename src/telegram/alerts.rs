//! Proactive Telegram notifications emitted by local sensors.

use std::{sync::Arc, time::Instant};

use teloxide::{prelude::*, types::InputFile};
use tokio::sync::{mpsc, watch};

use super::access::alert_chat_ids;
use crate::settings::{AlertDecision, RuntimeSettings, alert_decision};

/// Snapshot and confidence associated with a cat-presence transition.
#[derive(Clone, Debug)]
pub struct CatAlert {
    /// Highest confidence reported in the triggering frame.
    pub confidence: f32,
    /// JPEG snapshot captured at detection time.
    pub jpeg: Arc<[u8]>,
    /// Archived sighting ([`crate::cat_id`]) a reply to the alert labels.
    pub sighting_id: Option<Arc<str>>,
    /// Name of the camera that saw the cat, when several are configured.
    pub camera: Option<Arc<str>>,
    /// Id of that camera ([`crate::cameras::MAIN_ID`], `cam2`…), for the link.
    pub camera_id: Arc<str>,
}

/// Environment variable with the address BMO's web is reached at from
/// outside (the Tailscale Serve URL), e.g. `https://bmo.example.ts.net`.
pub const PUBLIC_URL_ENV: &str = "BMO_PUBLIC_URL";

/// Link to the live view of `camera_id` under `public_url`, if one is set.
pub fn live_link(public_url: Option<&str>, camera_id: &str) -> Option<String> {
    let base = public_url?.trim().trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return None;
    }
    Some(if camera_id == crate::cameras::MAIN_ID {
        format!("{base}/live")
    } else {
        format!("{base}/live?camera={camera_id}")
    })
}

/// Telegram caption for a cat alert, naming the camera when known and
/// ending with a link to its live view when `public_url` is set.
pub fn alert_caption(alert: &CatAlert, public_url: Option<&str>) -> String {
    let confidence = alert.confidence * 100.0;
    let mut caption = match alert.camera.as_deref() {
        Some(camera) => format!(
            "🐈 He detectado un gato en la cámara «{camera}» (confianza: {confidence:.0} %)."
        ),
        None => format!("🐈 He detectado un gato (confianza: {confidence:.0} %)."),
    };
    if let Some(link) = live_link(public_url, &alert.camera_id) {
        caption.push_str("\n📺 Verla en directo: ");
        caption.push_str(&link);
    }
    caption
}

/// Deliver cat alerts only to the shared group, honouring the alert toggle,
/// daily schedule and cooldown from the runtime settings.
pub async fn run_cat_alert_notifier(
    token: Option<String>,
    mut alerts: mpsc::Receiver<CatAlert>,
    settings: watch::Receiver<RuntimeSettings>,
    embedder: Arc<crate::cat_id::embedder::Embedder>,
) {
    let Some(token) = token.filter(|value| !value.is_empty()) else {
        tracing::warn!("Telegram cat alerts disabled: no bot token configured");
        while alerts.recv().await.is_some() {}
        return;
    };
    let client = match teloxide::net::default_reqwest_settings()
        .local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
        .timeout(std::time::Duration::from_secs(40))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            tracing::error!(%error, "failed to build Telegram alert client");
            return;
        }
    };
    let bot = Bot::with_client(token, client);
    let public_url = std::env::var(PUBLIC_URL_ENV).ok();
    if public_url.as_deref().and_then(|url| live_link(Some(url), crate::cameras::MAIN_ID)).is_none() {
        tracing::warn!("{PUBLIC_URL_ENV} unset or not an http(s) URL; cat alerts go without a camera link");
    }
    let mut last_sent: Option<Instant> = None;
    let archive = crate::cat_id::CatArchive::from_env();
    let names = crate::cat_id::CatNames::from_env();
    if embedder.available() {
        let warm = embedder.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = warm.warm_up() {
                tracing::warn!(%error, "cat id worker did not start");
            }
        });
    } else {
        tracing::info!("cat identifier not installed (scripts/download-models.sh catid); alerts won't name the cat");
    }

    while let Some(mut alert) = alerts.recv().await {
        let decision = {
            let current = settings.borrow();
            // A camera renamed in the settings is named that way at once.
            if let Some(name) = current.camera_name(&alert.camera_id) {
                alert.camera = Some(Arc::from(name));
            }
            alert_decision(
                &current,
                &alert.camera_id,
                chrono::Local::now().time(),
                last_sent.map(|sent| sent.elapsed()),
            )
        };
        if decision != AlertDecision::Send {
            tracing::info!(?decision, camera = %alert.camera_id, "cat alert suppressed by runtime settings");
            continue;
        }
        let guesses = identify(&archive, &embedder, alert.sighting_id.as_deref()).await;
        if guesses.as_deref().is_some_and(crate::cat_id::identify::surely_not_a_cat) {
            // The owner has labelled crops like this one «No es un gato»:
            // the sighting stays archived for review, but nobody is paged.
            tracing::info!(camera = %alert.camera_id, sighting = ?alert.sighting_id, "cat alert suppressed: surely not a cat");
            continue;
        }
        let mut caption = alert_caption(&alert, public_url.as_deref());
        if let Some(line) = guesses.as_deref().and_then(crate::cat_id::identify::caption_line) {
            caption.push('\n');
            caption.push_str(&line);
        }
        let mut delivered = false;
        for &chat_id in alert_chat_ids() {
            let photo = InputFile::memory(alert.jpeg.to_vec()).file_name("cat-detection.jpg");
            let mut request = bot.send_photo(ChatId(chat_id), photo).caption(caption.clone());
            if let Some(markup) = alert
                .sighting_id
                .as_deref()
                .and_then(|id| super::cat_buttons::keyboard(id, &names, None))
            {
                request = request.reply_markup(markup);
            }
            match request.await
            {
                Ok(message) => {
                    delivered = true;
                    tracing::info!(chat_id, "Telegram cat alert sent");
                    if let Some(sighting_id) = alert.sighting_id.clone() {
                        link_alert_message(&archive, chat_id, message.id.0, sighting_id).await;
                    }
                }
                Err(error) => {
                    tracing::warn!(chat_id, %error, "failed to send Telegram cat alert");
                }
            }
        }
        if delivered {
            last_sent = Some(Instant::now());
        }
    }
}

/// Longest wait for the cat identifier before the alert goes out without it.
const IDENTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The identifier's guesses for the sighting's crops, when it is installed
/// and answers in time.
async fn identify(
    archive: &crate::cat_id::CatArchive,
    embedder: &Arc<crate::cat_id::embedder::Embedder>,
    sighting_id: Option<&str>,
) -> Option<Vec<Option<crate::cat_id::identify::Guess>>> {
    let id = sighting_id?.to_string();
    if !embedder.available() {
        return None;
    }
    let (archive, embedder) = (archive.clone(), embedder.clone());
    let task = tokio::task::spawn_blocking(move || crate::cat_id::identify::identify(&archive, &embedder, &id));
    match tokio::time::timeout(IDENTIFY_TIMEOUT, task).await {
        Ok(Ok(Ok(guesses))) => {
            tracing::info!(?guesses, "cat identified");
            Some(guesses)
        }
        Ok(Ok(Err(error))) => {
            tracing::warn!(%error, "cat identification failed");
            None
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "cat identification task failed");
            None
        }
        Err(_) => {
            tracing::warn!("cat identification timed out");
            None
        }
    }
}

/// Remember which sighting an alert message shows, so a reply quoting it
/// can label it.
async fn link_alert_message(
    archive: &crate::cat_id::CatArchive,
    chat_id: i64,
    message_id: i32,
    sighting_id: Arc<str>,
) {
    let archive = archive.clone();
    let linked =
        tokio::task::spawn_blocking(move || archive.link_message(chat_id, message_id, &sighting_id))
            .await;
    match linked {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, chat_id, "failed to link cat alert to its sighting"),
        Err(error) => tracing::warn!(%error, "cat alert link task failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(camera: Option<&str>, id: &str) -> CatAlert {
        CatAlert {
            confidence: 0.834,
            jpeg: Arc::from(&[][..]),
            sighting_id: None,
            camera: camera.map(Arc::from),
            camera_id: Arc::from(id),
        }
    }

    #[test]
    fn caption_names_the_camera_only_when_known() {
        assert_eq!(
            alert_caption(&alert(None, "main"), None),
            "🐈 He detectado un gato (confianza: 83 %)."
        );
        assert_eq!(
            alert_caption(&alert(Some("Yi"), "cam2"), None),
            "🐈 He detectado un gato en la cámara «Yi» (confianza: 83 %)."
        );
    }

    #[test]
    fn caption_links_to_the_camera_live_view() {
        let url = Some("https://bmo.example.ts.net/");
        assert_eq!(
            alert_caption(&alert(None, "main"), url),
            "🐈 He detectado un gato (confianza: 83 %).\n📺 Verla en directo: https://bmo.example.ts.net/live"
        );
        assert_eq!(
            alert_caption(&alert(Some("Yi"), "cam2"), url),
            "🐈 He detectado un gato en la cámara «Yi» (confianza: 83 %).\n📺 Verla en directo: https://bmo.example.ts.net/live?camera=cam2"
        );
    }

    #[test]
    fn no_link_without_a_usable_public_url() {
        assert_eq!(live_link(None, "main"), None);
        assert_eq!(live_link(Some("  "), "main"), None);
        assert_eq!(live_link(Some("bmo.example.ts.net"), "main"), None);
    }
}
