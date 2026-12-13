//! The litter-box log at work: identifies the visits of the camera marked
//! as the litter box, checks each cat's habits every hour and tells the
//! Telegram alert chats about sharp changes (once a day per cat and kind),
//! and builds the table for `/api/litter` and Telegram's `/arenero`.
//! The logic is in [`crate::cat_id::litter`].

use std::{collections::HashMap, sync::Arc, time::Duration};

use chrono::{DateTime, Local, Utc};

use crate::{
    cat_id::{
        CatArchive, CatNames,
        embedder::Embedder,
        identify,
        litter::{self, Day, Visit},
    },
    state::AppState,
};

/// Time between two checks of the cats' habits.
const CHECK_INTERVAL: Duration = Duration::from_secs(3600);
/// History read for the checks (the baseline week plus the last day).
const HISTORY_DAYS: i64 = litter::BASELINE_DAYS + 2;

/// Visits of `camera_id` since `since`, first asking the identifier about
/// the ones nobody has named yet (blocking).
pub fn visits(
    archive: &CatArchive,
    embedder: &Embedder,
    camera_id: &str,
    since: DateTime<Utc>,
) -> anyhow::Result<Vec<Visit>> {
    let sightings: Vec<_> = archive
        .list(usize::MAX)?
        .into_iter()
        .filter(|s| s.camera_id == camera_id && s.started_at >= since)
        .collect();
    let unknown: Vec<&str> = sightings
        .iter()
        .filter(|s| s.review.is_none() && s.identified_at.is_none() && !s.crops.is_empty())
        // A person the detector saw is not a question for the cat identifier.
        .filter(|s| s.kind != crate::cat_id::archive::EventType::Person && !s.is_person_detection())
        .map(|s| s.id.as_str())
        .collect();
    if unknown.is_empty() || !embedder.available() {
        return Ok(litter::visits(&sightings));
    }
    let gallery = identify::gallery(archive, embedder)?;
    for id in &unknown {
        if let Err(error) = identify::identify_with(archive, embedder, &gallery, id) {
            tracing::warn!(%error, id, "could not identify a litter-box visit");
        }
    }
    // Re-read: the guesses are stored on the sightings.
    let sightings: Vec<_> = archive
        .list(usize::MAX)?
        .into_iter()
        .filter(|s| s.camera_id == camera_id && s.started_at >= since)
        .collect();
    Ok(litter::visits(&sightings))
}

/// The litter-box table of the last `days` days, with the camera's id and
/// name, or `None` when no camera is marked as the litter box.
pub async fn table(
    state: &AppState,
    days: u32,
) -> anyhow::Result<Option<(String, String, Vec<Day>)>> {
    let settings = state.settings.current();
    let Some(camera_id) = settings.litter_camera().map(str::to_string) else {
        return Ok(None);
    };
    let name = settings
        .camera_name(&camera_id)
        .map(str::to_string)
        .or_else(|| {
            state
                .cameras
                .all()
                .find(|c| c.id == camera_id)
                .map(|c| c.name.clone())
        })
        .unwrap_or_else(|| camera_id.clone());
    let embedder = state.cat_embedder.clone();
    let since = Utc::now() - chrono::Duration::days(i64::from(days) + 1);
    let id = camera_id.clone();
    let visits =
        tokio::task::spawn_blocking(move || visits(&CatArchive::from_env(), &embedder, &id, since))
            .await??;
    Ok(Some((
        camera_id,
        name,
        litter::daily(&visits, days, Local::now().date_naive()),
    )))
}

/// The `/arenero` answer.
pub async fn summary(state: &AppState) -> String {
    match table(state, litter::BASELINE_DAYS as u32 + 1).await {
        Ok(Some((_, name, days))) => litter::summary(&days, CatNames::from_env().names(), &name),
        Ok(None) => "Ninguna cámara vigila el arenero. Márcala en la web: Cámaras › Avisos › «Vigila el arenero».".to_string(),
        Err(error) => {
            tracing::warn!(%error, "litter summary failed");
            "No he podido leer el registro del arenero.".to_string()
        }
    }
}

/// Check every hour and send habit changes to the alert chats.
pub async fn run(state: Arc<AppState>, token: Option<String>) {
    let bot = crate::health::alert_bot(token);
    let mut sent: HashMap<(String, bool), DateTime<Utc>> = HashMap::new();
    loop {
        tokio::time::sleep(CHECK_INTERVAL).await;
        let settings = state.settings.current();
        let Some(camera_id) = settings.litter_camera().map(str::to_string) else {
            continue;
        };
        let embedder = state.cat_embedder.clone();
        let since = Utc::now() - chrono::Duration::days(HISTORY_DAYS);
        let visits = match tokio::task::spawn_blocking(move || {
            visits(&CatArchive::from_env(), &embedder, &camera_id, since)
        })
        .await
        {
            Ok(Ok(visits)) => visits,
            Ok(Err(error)) => {
                tracing::warn!(%error, "litter check failed");
                continue;
            }
            Err(error) => {
                tracing::warn!(%error, "litter check task failed");
                continue;
            }
        };
        let now = Utc::now();
        for change in litter::habit_changes(&visits, CatNames::from_env().names(), now) {
            let key = (change.cat.clone(), change.more);
            if sent
                .get(&key)
                .is_some_and(|at| now - *at < chrono::Duration::days(1))
            {
                continue;
            }
            tracing::info!(cat = %change.cat, more = change.more, "litter habit change");
            if let (Some(bot), true) = (&bot, settings.health_alerts) {
                crate::health::send(bot, &change.message).await;
            }
            sent.insert(key, now);
        }
    }
}
