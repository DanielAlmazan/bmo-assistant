//! Person detections the owner doesn't need to look at: every
//! [`CHECK_INTERVAL`] the person identifier compares each new one with the
//! owner's «Persona» / «Nada» answers
//! ([`crate::cat_id::identify::check_new_people`]). The ones it is sure show
//! nobody (a plug, a coat) are proposed as «BMO cree: nada» on the Eventos
//! page; nothing is hidden or dropped.

use std::{sync::Arc, time::Duration};

use crate::{cat_id::CatArchive, state::AppState};

/// Time between two checks.
const CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// Check new person detections forever (while the identifier is installed).
pub async fn run(state: Arc<AppState>) {
    let mut interval = tokio::time::interval(CHECK_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let embedder = state.cat_embedder.clone();
        if !embedder.available() {
            continue;
        }
        let checked = tokio::task::spawn_blocking(move || {
            crate::cat_id::identify::check_new_people(&CatArchive::from_env(), &embedder)
        })
        .await;
        match checked {
            Ok(Ok(0)) => {}
            Ok(Ok(nobody)) => tracing::info!(nobody, "person detections that show nobody"),
            Ok(Err(error)) => tracing::warn!(%error, "could not check new person detections"),
            Err(error) => tracing::warn!(%error, "person check task failed"),
        }
    }
}
