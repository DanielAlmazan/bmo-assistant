//! Routines that run by themselves: at a time of day, or when a device
//! turns on or off (the "Cuando ocurra esto" of the routines page).
//!
//! Voice triggers are not here: they are trigger phrases, resolved with
//! every message ([`crate::tools::commands::resolve_trigger`]). Both
//! paths build the same plan ([`crate::tools::commands::routine_plan`]).
//!
//! A routine that fires by itself speaks only if it has a reply of its
//! own, on the Pi's speaker; otherwise it runs in silence and problems are
//! logged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, Timelike};

use crate::state::AppState;
use crate::tools::commands::{self, Scene};

/// A routine fired by a device does not fire again within this time, so
/// two routines that switch each other's trigger cannot loop.
const DEVICE_COOLDOWN: Duration = Duration::from_secs(5);
/// How often to look for the domotics connection before it exists.
const DOMOTICS_POLL: Duration = Duration::from_secs(5);

/// Start the time and device trigger loops. `output_device` is the
/// PipeWire target replies are spoken on.
pub fn spawn(state: Arc<AppState>, output_device: String) {
    tokio::spawn(time_loop(state.clone(), output_device.clone()));
    tokio::spawn(device_loop(state, output_device));
}

/// Every minute, run the enabled routines scheduled for it.
async fn time_loop(state: Arc<AppState>, output_device: String) {
    let mut last = None;
    loop {
        let now = Local::now();
        let wait = 60.0 - f64::from(now.second()) - f64::from(now.nanosecond() % 1_000_000_000) / 1e9;
        tokio::time::sleep(Duration::from_secs_f64(wait.max(0.05))).await;

        let now = Local::now();
        let minute = (now.date_naive(), now.hour(), now.minute());
        if last == Some(minute) {
            continue; // woke up a hair early
        }
        last = Some(minute);
        let weekday = now.weekday().number_from_monday() as u8;
        let catalog = state.catalog.current();
        for scene in catalog.scenes.iter().filter(|s| s.enabled) {
            if scene.schedules.iter().any(|s| s.fires_at(now.time(), weekday)) {
                let why = format!("hora {:02}:{:02}", now.hour(), now.minute());
                tokio::spawn(fire(state.clone(), scene.clone(), why, output_device.clone()));
            }
        }
    }
}

/// Run the enabled routines whose device trigger matches each on/off
/// change Zigbee2MQTT reports.
async fn device_loop(state: Arc<AppState>, output_device: String) {
    let mut changes = loop {
        let domotics = state.domotics.read().await.clone();
        if let Some(changes) = domotics.and_then(|d| d.subscribe_changes()) {
            break changes;
        }
        tokio::time::sleep(DOMOTICS_POLL).await;
    };
    let mut last_fired: HashMap<String, Instant> = HashMap::new();
    loop {
        let change = match changes.recv().await {
            Ok(change) => change,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                tracing::warn!(missed, "routines: device changes lagged");
                continue;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        };
        let catalog = state.catalog.current();
        for scene in matching(&catalog.scenes, &change.device, change.on) {
            if last_fired.get(&scene.name).is_some_and(|at| at.elapsed() < DEVICE_COOLDOWN) {
                tracing::info!(routine = %scene.name, "routines: device trigger ignored (cooldown)");
                continue;
            }
            last_fired.insert(scene.name.clone(), Instant::now());
            let why = format!("«{}» se ha {}", change.device, if change.on { "encendido" } else { "apagado" });
            tokio::spawn(fire(state.clone(), scene.clone(), why, output_device.clone()));
        }
    }
}

/// Enabled routines triggered by `device` turning `on`/off.
fn matching<'a>(scenes: &'a [Scene], device: &'a str, on: bool) -> impl Iterator<Item = &'a Scene> {
    scenes
        .iter()
        .filter(move |s| s.enabled && s.device_triggers.iter().any(|t| t.device == device && t.on == on))
}

/// Run one routine and speak its reply, if it has one.
async fn fire(state: Arc<AppState>, scene: Scene, why: String, output_device: String) {
    let ctx = state.tools.command_context().await;
    let Some(plan) = commands::routine_plan(&state.tools, &ctx, &scene, &why) else {
        tracing::warn!(routine = %scene.name, "routines: no control tool; not run");
        return;
    };
    let reply = commands::run(&plan).await;
    tracing::info!(routine = %scene.name, %why, %reply, "routines: ran by itself");
    if scene.reply.is_none() {
        if reply != commands::SILENT_ACK {
            tracing::warn!(routine = %scene.name, %reply, "routines: silent routine had problems");
        }
        return;
    }
    let text = crate::tts::spoken_text(&reply);
    let tts = state.tts.read().await.clone();
    if let Err(error) = crate::tts::speaker::speak(&state, tts.as_ref(), &text, &output_device, "bmo_routine").await {
        tracing::warn!(routine = %scene.name, "routines: reply could not be spoken: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::commands::catalog::{DeviceTrigger, Schedule};

    #[test]
    fn only_enabled_routines_with_that_trigger_match() {
        let trigger = |device: &str, on: bool| DeviceTrigger { device: device.into(), on };
        let scenes = vec![
            Scene { name: "a".into(), device_triggers: vec![trigger("puerta", true)], ..Scene::default() },
            Scene { name: "b".into(), device_triggers: vec![trigger("puerta", false)], ..Scene::default() },
            Scene { name: "c".into(), enabled: false, device_triggers: vec![trigger("puerta", true)], ..Scene::default() },
        ];
        let names: Vec<&str> = matching(&scenes, "puerta", true).map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a"]);
    }

    #[test]
    fn schedules_fire_on_their_minute_and_days() {
        let t = |h, m| chrono::NaiveTime::from_hms_opt(h, m, 30).expect("time");
        let weekdays = Schedule { at: "07:30".into(), days: vec![1, 2, 3, 4, 5] };
        assert!(weekdays.fires_at(t(7, 30), 1));
        assert!(!weekdays.fires_at(t(7, 30), 6));
        assert!(!weekdays.fires_at(t(7, 31), 1));
        let daily = Schedule { at: "23:00".into(), days: vec![] };
        assert!(daily.fires_at(t(23, 0), 7));
    }
}
