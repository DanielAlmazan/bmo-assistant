//! Proactive Telegram notifications emitted by local sensors.

use std::sync::Arc;

use teloxide::{prelude::*, types::InputFile};
use tokio::sync::mpsc;

use super::access::alert_chat_ids;

/// Snapshot and confidence associated with a cat-presence transition.
#[derive(Clone, Debug)]
pub struct CatAlert {
    /// Highest confidence reported in the triggering frame.
    pub confidence: f32,
    /// JPEG snapshot captured at detection time.
    pub jpeg: Arc<[u8]>,
}

/// Deliver cat alerts only to the shared group.
pub async fn run_cat_alert_notifier(token: Option<String>, mut alerts: mpsc::Receiver<CatAlert>) {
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

    while let Some(alert) = alerts.recv().await {
        let caption = format!(
            "🐈 He detectado un gato (confianza: {:.0} %).",
            alert.confidence * 100.0
        );
        for &chat_id in alert_chat_ids() {
            let photo = InputFile::memory(alert.jpeg.to_vec()).file_name("cat-detection.jpg");
            match bot
                .send_photo(ChatId(chat_id), photo)
                .caption(caption.clone())
                .await
            {
                Ok(_) => tracing::info!(chat_id, "Telegram cat alert sent"),
                Err(error) => {
                    tracing::warn!(chat_id, %error, "failed to send Telegram cat alert");
                }
            }
        }
    }
}
