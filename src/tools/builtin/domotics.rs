//! Device control and status, resolved from text by
//! [`commands`](crate::tools::commands).
//!
//! - `control_device`: "enciende la luz del pasillo", "apaga el salón y la
//!   cocina", "enciende el monitor y el interruptor del despacho", "activa
//!   el modo noche", "apaga todas las luces". It also runs routines fired
//!   by a trigger phrase, including ones that only answer.
//! - `device_status`: "¿está encendida la luz del pasillo?", "¿qué
//!   dispositivos tienes?".
//!
//! Both are intent-only: the LLM never sees them, so its streaming path
//! (and latency) is unchanged.

use serde::{Deserialize, Serialize};

use crate::domotics::{CONFIRM_TIMEOUT, SetError};
use crate::tools::commands::{self, oops};
use crate::tools::commands::{
    Backend, Clause, ClauseMatch, DomoticsSlot, ResolveContext, Target, Verb,
};
use crate::tools::intents::normalize;
use crate::tools::{Tool, ToolError};

/// One on/off order for one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAction {
    /// Zigbee2MQTT friendly name, or the Wi-Fi backend's name.
    pub device: String,
    /// Target state.
    pub on: bool,
    /// How to reach the device.
    #[serde(default, skip_serializing_if = "Backend::is_zigbee")]
    pub backend: Backend,
}

/// Arguments of `control_device`, built by [`ControlDevice::match_clause`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlArgs {
    /// Orders, in execution order.
    pub actions: Vec<DeviceAction>,
    /// Confirmation ("He encendido la luz del pasillo."), shown by the
    /// dry run; only said when [`ControlArgs::speak`] is set.
    pub reply: String,
    /// Whether to say `reply`. Device orders are silent unless a routine
    /// sets its own reply; problems (unknown device, Wi-Fi not reachable,
    /// failures) are always said.
    #[serde(default)]
    pub speak: bool,
    /// Say `reply` on the Pi's speaker instead of answering with it, so it
    /// is heard there whatever channel the order came from (a routine set
    /// to "Raspberry Pi"). Problems still go back to that channel.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_pi: bool,
    /// Set BMO's speaker to this percent first (a routine's «Volumen de
    /// BMO»), so its reply is already heard at the new level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u8>,
}

/// Turns devices, rooms and scenes on and off.
pub struct ControlDevice {
    domotics: DomoticsSlot,
    pi_voice: Option<PiVoice>,
}

/// Sends text to be spoken on the Pi's speaker (see
/// [`crate::routines::spawn_pi_voice`]).
pub type PiVoice = tokio::sync::mpsc::UnboundedSender<String>;

impl ControlDevice {
    /// Tool that switches devices through `domotics` (filled at startup).
    pub fn new(domotics: DomoticsSlot) -> Self {
        Self {
            domotics,
            pi_voice: None,
        }
    }

    /// Speak the replies of routines set to "Raspberry Pi" through
    /// `pi_voice`. Without it they are answered like any other reply.
    pub fn with_pi_voice(mut self, pi_voice: PiVoice) -> Self {
        self.pi_voice = Some(pi_voice);
        self
    }

    /// The channel for `args.reply` when it must be said on the Pi.
    fn pi_target(&self, args: &ControlArgs) -> Option<&PiVoice> {
        self.pi_voice.as_ref().filter(|_| args.speak && args.on_pi)
    }
}

/// Queue `reply` on the Pi's speaker.
fn say_on_pi(pi_voice: &PiVoice, reply: &str) {
    if pi_voice.send(reply.to_string()).is_err() {
        tracing::warn!(%reply, "control_device: Pi voice is gone; reply not spoken");
    }
}

/// Words removed from a clause to keep only what it points at.
const COURTESY: &[&str] = &[
    "por", "favor", "porfa", "porfi", "bmo", "bimo", "oye", "ahora", "ya", "me", "puedes",
    "podrias",
];

/// The clause minus verbs and courtesy words: "Enciende la luz del
/// pasillo, por favor" → "la luz del pasillo". Keeps the user's articles,
/// so the confirmation sounds natural without knowing each device's
/// grammatical gender.
pub fn object_phrase(clause: &Clause) -> String {
    clause
        .text
        .split_whitespace()
        .filter(|word| {
            let key = normalize(word);
            !key.is_empty()
                && !COURTESY.contains(&key.as_str())
                && !crate::tools::commands::is_verb_word(&key)
        })
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Upper-case the first letter.
pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[async_trait::async_trait]
impl Tool for ControlDevice {
    fn name(&self) -> &'static str {
        "control_device"
    }

    fn description(&self) -> &'static str {
        "Enciende o apaga dispositivos, habitaciones y escenas de la casa."
    }

    fn parameter_schema(&self) -> &'static str {
        r#"{"actions":[{"device":"luz pasillo","on":true}],"reply":"..."}"#
    }

    fn intent_only(&self) -> bool {
        true
    }

    fn match_clause(&self, clause: &Clause, ctx: &ResolveContext) -> ClauseMatch {
        let Some(verb) = clause.verb else {
            return ClauseMatch::NoMatch;
        };
        let targets = ctx.targets(clause);
        if targets.is_empty() {
            return ClauseMatch::NoMatch;
        }
        let on = verb == Verb::On;
        let mut volume: Option<u8> = None;
        let mut actions: Vec<DeviceAction> = Vec::new();
        let mut push = |device: &str, on: bool| {
            actions.retain(|a| a.device != device);
            actions.push(DeviceAction {
                device: device.to_string(),
                on,
                backend: ctx.backend_of(device),
            });
        };
        let mut scene = false;
        let mut scene_reply: Option<String> = None;
        let mut on_pi = false;
        for target in &targets {
            match target {
                Target::Invalid(reason) => return ClauseMatch::Invalid(reason.clone()),
                Target::Device { name, .. } => push(name, on),
                Target::Room { name, devices } => {
                    if devices.is_empty() {
                        return ClauseMatch::Invalid(format!(
                            "En «{name}» no hay ningún dispositivo todavía."
                        ));
                    }
                    devices.iter().for_each(|d| push(d, on));
                }
                Target::Group { devices, .. } => devices.iter().for_each(|d| push(d, on)),
                Target::All => {
                    let names = ctx.device_names();
                    if names.is_empty() {
                        return ClauseMatch::Invalid(
                            "No conozco ningún dispositivo todavía.".into(),
                        );
                    }
                    names.iter().for_each(|d| push(d, on));
                }
                Target::Scene { name } => {
                    if !on {
                        return ClauseMatch::Invalid(format!(
                            "«{name}» es una escena: se activa, pero no se puede desactivar."
                        ));
                    }
                    scene = true;
                    if let Some(found) = ctx.catalog.scenes.iter().find(|s| s.name == *name) {
                        volume = volume.or(commands::scene_volume(found));
                        commands::scene_steps(ctx, found)
                            .iter()
                            .for_each(|(d, on)| push(d, *on));
                        if targets.len() == 1 {
                            scene_reply = found.reply.clone();
                            on_pi = found.speak_on == commands::SpeakOn::Pi;
                        }
                    }
                }
            }
        }
        if !clause.except.is_empty() {
            // "apaga todo menos la cocina": the order minus what it names.
            let left_out = match ctx.excepted(clause) {
                Ok(devices) => devices,
                Err(reason) => return ClauseMatch::Invalid(reason),
            };
            actions.retain(|a| !left_out.contains(&a.device));
            if actions.is_empty() {
                let what = if on { "encender" } else { "apagar" };
                return ClauseMatch::Invalid(format!("Así no queda nada que {what}."));
            }
        }
        let past = match (scene, on) {
            (true, _) => "He activado",
            (false, true) => "He encendido",
            (false, false) => "He apagado",
        };
        let object = object_phrase(clause);
        let speak = scene_reply.is_some();
        let reply = match scene_reply {
            Some(reply) => reply,
            None if object.is_empty() => format!("{past} lo que me has pedido."),
            None => format!("{past} {object}."),
        };
        let args = ControlArgs {
            actions,
            reply,
            speak,
            on_pi,
            volume,
        };
        match serde_json::to_string(&args) {
            Ok(json) => ClauseMatch::Call(json),
            Err(error) => {
                tracing::warn!(%error, "control_device: could not encode arguments");
                ClauseMatch::NoMatch
            }
        }
    }

    async fn execute(&self, args: &str) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError {
            name: self.name().into(),
            source,
        };
        let args: ControlArgs = serde_json::from_str(args).map_err(|e| fail(e.into()))?;
        let volume_problem = match args.volume {
            Some(percent) => set_volume(percent).await,
            None => None,
        };
        let reply = self.run(&args).await?;
        Ok(with_problem(volume_problem, reply))
    }

    fn user_facing_summary(&self, _user_message: &str, result: &str) -> Option<String> {
        Some(result.to_string())
    }
}

/// Set BMO's speaker to `percent`; what to say if it failed.
async fn set_volume(percent: u8) -> Option<String> {
    let level = f32::from(percent.min(100)) / 100.0;
    match crate::volume::set(level).await {
        Ok(_) => {
            tracing::info!(percent, "routine set the volume");
            None
        }
        Err(error) => {
            tracing::warn!(%error, percent, "routine could not set the volume");
            Some(oops::mark("No he podido cambiar el volumen."))
        }
    }
}

/// `reply` with a `problem` said first, if any.
fn with_problem(problem: Option<String>, reply: String) -> String {
    match problem {
        Some(problem) if reply.trim().is_empty() => problem,
        Some(problem) => format!("{problem} {reply}"),
        None => reply,
    }
}

impl ControlDevice {
    /// The device part of [`Tool::execute`]: switch, then reply.
    async fn run(&self, args: &ControlArgs) -> Result<String, ToolError> {
        let pi_voice = self.pi_target(args);
        // Said on the Pi instead: this channel only hears about problems.
        let done = args
            .speak
            .then_some(args.reply.as_str())
            .filter(|_| pi_voice.is_none());
        if args.actions.is_empty() {
            // A routine that only answers.
            if let Some(pi_voice) = pi_voice {
                say_on_pi(pi_voice, &args.reply);
            }
            return Ok(done.unwrap_or_default().to_string());
        }
        let domotics = self.domotics.read().await.clone();
        // Wi-Fi devices can be catalogued before BMO can reach them: skip
        // them and say so instead of failing the whole order.
        let wifi_ready = domotics.as_ref().is_some_and(|d| d.has_wifi_backend());
        let (skipped, runnable): (Vec<&DeviceAction>, Vec<&DeviceAction>) = args
            .actions
            .iter()
            .partition(|a| a.backend == Backend::Wifi && !wifi_ready);
        let skipped: Vec<String> = skipped.into_iter().map(|a| a.device.clone()).collect();
        if !skipped.is_empty() {
            tracing::info!(devices = ?skipped, "no Wi-Fi backend; skipping Wi-Fi devices");
        }
        let reply = self.switch(&runnable, &skipped, domotics, done).await;
        // After the orders, so "Apago las luces" is heard once they are
        // off. Problems are said where the order came from.
        if let (Some(pi_voice), Ok(_)) = (pi_voice, &reply) {
            say_on_pi(pi_voice, &args.reply);
        }
        reply
    }

    /// Send the `runnable` orders and build the reply: `done` when all
    /// went well, plus what went wrong.
    async fn switch(
        &self,
        runnable: &[&DeviceAction],
        skipped: &[String],
        domotics: Option<std::sync::Arc<crate::domotics::Domotics>>,
        done: Option<&str>,
    ) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError {
            name: self.name().into(),
            source,
        };
        if runnable.is_empty() {
            return Ok(wifi_pending_reply(done, skipped));
        }
        let domotics =
            domotics.ok_or_else(|| fail(anyhow::anyhow!("domotics is not connected")))?;
        // Every order goes out at once: Zigbee ones in one batch that waits
        // for the devices to confirm, Wi-Fi ones side by side.
        let orders = |backend: Backend| -> Vec<(String, bool)> {
            runnable
                .iter()
                .filter(|a| a.backend == backend)
                .map(|a| (a.device.clone(), a.on))
                .collect()
        };
        let (zigbee, wifi) = (orders(Backend::Zigbee), orders(Backend::Wifi));
        let (zigbee_results, wifi_results) = tokio::join!(
            domotics.set_many(&zigbee, CONFIRM_TIMEOUT),
            futures::future::join_all(wifi.iter().map(|(name, on)| {
                let domotics = domotics.clone();
                async move {
                    (
                        name.clone(),
                        domotics.set_wifi(name, *on).await.map_err(SetError::Failed),
                    )
                }
            })),
        );
        let results: Vec<(String, Result<(), SetError>)> =
            zigbee_results.into_iter().chain(wifi_results).collect();
        for (device, result) in &results {
            if let Err(error) = result {
                tracing::warn!(%device, "device command failed: {error:#}");
            }
        }
        Ok(outcome_reply(done, skipped, &results))
    }
}

/// "«a»", "«a» y «b»", "«a», «b» y «c»".
fn quoted_list(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("«{n}»")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} y {last}", rest.join(", ")),
    }
}

/// What `control_device` says after running: `done` (a routine's own
/// reply, if any), plus a note on Wi-Fi devices skipped for lack of a
/// backend. Empty when there is nothing to say.
/// Reply once every order has run: the routine's reply (only if at least
/// one device did switch), the Wi-Fi note, and one sentence per kind of
/// problem. Empty when everything went well and there is nothing to say.
pub fn outcome_reply(
    done: Option<&str>,
    skipped: &[String],
    results: &[(String, Result<(), SetError>)],
) -> String {
    let names = |pick: fn(&SetError) -> bool| -> Vec<String> {
        results
            .iter()
            .filter(|(_, r)| r.as_ref().err().is_some_and(pick))
            .map(|(name, _)| name.clone())
            .collect()
    };
    let unreachable = names(|e| matches!(e, SetError::Unreachable));
    let offline = names(|e| matches!(e, SetError::Offline));
    let silent = names(|e| matches!(e, SetError::NoReply(_)));
    let failed = names(|e| matches!(e, SetError::Failed(_)));
    let plural = |list: &[String], one: &str, many: &str| {
        format!(
            "{} {}",
            quoted_list(list),
            if list.len() == 1 { one } else { many }
        )
    };

    let any_ok = results.iter().any(|(_, r)| r.is_ok());
    let mut parts = vec![wifi_pending_reply(
        done.filter(|_| any_ok || results.is_empty()),
        skipped,
    )];
    if !unreachable.is_empty() {
        parts.push(oops::mark(&format!(
            "No he podido llegar a {}: la domótica no está en marcha ahora mismo.",
            quoted_list(&unreachable)
        )));
    }
    if !offline.is_empty() {
        parts.push(oops::mark(&plural(
            &offline,
            "está desconectado.",
            "están desconectados.",
        )));
    }
    if !silent.is_empty() {
        parts.push(oops::mark(&plural(
            &silent,
            "no me ha contestado.",
            "no me han contestado.",
        )));
    }
    if !failed.is_empty() {
        parts.push(oops::mark(&format!(
            "No he podido cambiar {}.",
            quoted_list(&failed)
        )));
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" ")
}

pub fn wifi_pending_reply(done: Option<&str>, skipped: &[String]) -> String {
    match (done, skipped.is_empty()) {
        (None, true) => String::new(),
        (Some(done), true) => done.to_string(),
        (Some(done), false) => format!(
            "{done} {}",
            oops::mark(&format!(
                "{} no: los dispositivos wifi todavía no los sé controlar.",
                quoted_list(skipped)
            ))
        ),
        (None, _) => oops::mark(&format!(
            "Todavía no sé controlar {}: los dispositivos wifi aún no están conectados a BMO.",
            quoted_list(skipped)
        )),
    }
}

/// Arguments of `device_status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusArgs {
    /// Devices to report; empty means "list every device".
    pub devices: Vec<String>,
    /// What the user called them ("la luz del pasillo"), for the reply.
    pub spoken: String,
    /// Whether the user used a feminine adjective or article.
    pub feminine: bool,
    /// Whether the user asked for a plural.
    pub plural: bool,
}

/// Reports device states and lists devices.
pub struct DeviceStatus {
    domotics: DomoticsSlot,
}

impl DeviceStatus {
    /// Tool that reads states from `domotics` (filled at startup).
    pub fn new(domotics: DomoticsSlot) -> Self {
        Self { domotics }
    }
}

const LIST_PHRASES: &[&str] = &[
    "que dispositivos",
    "dispositivos tienes",
    "dispositivos hay",
    "dispositivos conoces",
    "que luces",
    "luces tienes",
    "luces hay",
    "lista de dispositivos",
    "que puedes encender",
    "que puedes apagar",
];

const STATE_WORDS: &[&str] = &[
    "encendida",
    "encendido",
    "encendidas",
    "encendidos",
    "apagada",
    "apagado",
    "apagadas",
    "apagados",
    "prendida",
    "prendido",
];

const QUERY_WORDS: &[&str] = &["esta", "estan", "sigue", "siguen", "queda", "quedan"];

#[async_trait::async_trait]
impl Tool for DeviceStatus {
    fn name(&self) -> &'static str {
        "device_status"
    }

    fn description(&self) -> &'static str {
        "Dice si un dispositivo está encendido o qué dispositivos hay."
    }

    fn parameter_schema(&self) -> &'static str {
        r#"{"devices":["luz pasillo"],"spoken":"la luz del pasillo","feminine":true,"plural":false}"#
    }

    fn intent_only(&self) -> bool {
        true
    }

    fn match_clause(&self, clause: &Clause, ctx: &ResolveContext) -> ClauseMatch {
        if clause.verb.is_some() && !clause.inherited {
            return ClauseMatch::NoMatch;
        }
        let encode = |args: StatusArgs| match serde_json::to_string(&args) {
            Ok(json) => ClauseMatch::Call(json),
            Err(error) => {
                tracing::warn!(%error, "device_status: could not encode arguments");
                ClauseMatch::NoMatch
            }
        };
        if clause.has_any(LIST_PHRASES) {
            return encode(StatusArgs {
                devices: Vec::new(),
                spoken: String::new(),
                feminine: false,
                plural: true,
            });
        }
        let asks_state = clause.words().any(|w| STATE_WORDS.contains(&w))
            || clause.has("como esta")
            || clause.has("como estan")
            || clause.has("estado de");
        if !asks_state
            || !clause
                .words()
                .any(|w| QUERY_WORDS.contains(&w) || w == "estado")
        {
            return ClauseMatch::NoMatch;
        }
        let mut devices: Vec<String> = Vec::new();
        for target in ctx.targets(clause) {
            match target {
                Target::Device { name, .. } => devices.push(name),
                Target::Room { devices: room, .. } | Target::Group { devices: room, .. } => {
                    devices.extend(room)
                }
                Target::All => devices.extend(ctx.device_names()),
                Target::Invalid(reason) => return ClauseMatch::Invalid(reason),
                Target::Scene { .. } => {}
            }
        }
        devices.dedup();
        if devices.is_empty() {
            return ClauseMatch::NoMatch;
        }
        let spoken: String = object_phrase(clause)
            .split_whitespace()
            .filter(|w| {
                let key = normalize(w);
                !STATE_WORDS.contains(&key.as_str())
                    && !QUERY_WORDS.contains(&key.as_str())
                    && key != "como"
            })
            .collect::<Vec<_>>()
            .join(" ");
        let words: Vec<&str> = clause.words().collect();
        let feminine = words.iter().any(|w| {
            matches!(
                *w,
                "la" | "las" | "encendida" | "encendidas" | "apagada" | "apagadas" | "prendida"
            )
        });
        let plural = devices.len() > 1
            || words
                .iter()
                .any(|w| matches!(*w, "las" | "los" | "estan" | "siguen"));
        encode(StatusArgs {
            devices,
            spoken,
            feminine,
            plural,
        })
    }

    async fn execute(&self, args: &str) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError {
            name: self.name().into(),
            source,
        };
        let args: StatusArgs = serde_json::from_str(args).map_err(|e| fail(e.into()))?;
        let live = match self.domotics.read().await.clone() {
            Some(domotics) => domotics.local_devices().await,
            None => Vec::new(),
        };
        Ok(status_reply(&args, &live))
    }

    fn user_facing_summary(&self, _user_message: &str, result: &str) -> Option<String> {
        Some(result.to_string())
    }
}

/// Build the spoken status from live device states. Pure, for tests.
pub fn status_reply(args: &StatusArgs, live: &[crate::domotics::DeviceInfo]) -> String {
    if args.devices.is_empty() {
        return match live.len() {
            0 => "Ahora mismo no veo ningún dispositivo conectado.".into(),
            1 => format!("Conozco un dispositivo: {}.", live[0].name),
            n => format!(
                "Conozco {n} dispositivos: {}.",
                live.iter()
                    .map(|d| d.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
    }
    let state = |name: &str| {
        live.iter()
            .find(|d| d.name == name)
            .and_then(|d| d.state.as_deref())
    };
    if args.devices.len() == 1
        || args
            .devices
            .iter()
            .all(|d| state(d) == state(&args.devices[0]))
    {
        let adjective = match state(&args.devices[0]) {
            Some(s) if s.eq_ignore_ascii_case("on") => "encendid",
            Some(s) if s.eq_ignore_ascii_case("off") => "apagad",
            _ => {
                return oops::mark(&format!(
                    "No sé cómo está {}: no me ha llegado su estado.",
                    args.spoken
                ));
            }
        };
        let ending = match (args.feminine, args.plural) {
            (true, true) => "as",
            (true, false) => "a",
            (false, true) => "os",
            (false, false) => "o",
        };
        let verb = if args.plural { "están" } else { "está" };
        return format!("{} {verb} {adjective}{ending}.", capitalize(&args.spoken));
    }
    let list = |wanted: &str| {
        let names: Vec<&str> = args
            .devices
            .iter()
            .filter(|d| state(d).is_some_and(|s| s.eq_ignore_ascii_case(wanted)))
            .map(String::as_str)
            .collect();
        if names.is_empty() {
            "ninguno".to_string()
        } else {
            names.join(", ")
        }
    };
    format!("Encendidos: {}. Apagados: {}.", list("on"), list("off"))
}

#[cfg(test)]
mod tests {
    /// The reply without the invisible problem marks (see `oops`).
    fn plain(text: String) -> String {
        text.replace('\u{1}', "")
    }

    use super::*;
    use crate::domotics::DeviceInfo;
    use crate::tools::commands::catalog::{
        Catalog, DeviceEntry, DeviceKind, Room, Scene, SceneAction,
    };
    use crate::tools::commands::{LiveDevice, split_clauses};
    use std::sync::Arc;

    #[test]
    fn a_volume_problem_is_said_first() {
        assert_eq!(with_problem(None, "✓".into()), "✓");
        assert_eq!(
            plain(with_problem(
                Some(oops::mark("Sin volumen.")),
                String::new()
            )),
            "Sin volumen."
        );
        assert_eq!(
            plain(with_problem(
                Some(oops::mark("Sin volumen.")),
                "Hecho.".into()
            )),
            "Sin volumen. Hecho."
        );
    }

    #[test]
    fn activating_a_routine_carries_its_volume() {
        let mut ctx = ctx();
        ctx.catalog.scenes[0].actions.push(SceneAction::volume(30));
        let clauses = split_clauses("activa el modo noche");
        let ClauseMatch::Call(json) =
            ControlDevice::new(Default::default()).match_clause(&clauses[0], &ctx)
        else {
            panic!("call");
        };
        let args: ControlArgs = serde_json::from_str(&json).expect("args");
        assert_eq!(args.volume, Some(30));
        assert_eq!(args.actions.len(), 1, "the light is still switched");
    }

    fn ctx() -> ResolveContext {
        ResolveContext {
            catalog: Catalog {
                rooms: vec![Room {
                    name: "pasillo".into(),
                    aliases: vec![],
                }],
                devices: vec![DeviceEntry {
                    name: "luz pasillo".into(),
                    room: Some("pasillo".into()),
                    kind: Some(DeviceKind::Light),
                    ..DeviceEntry::default()
                }],
                scenes: vec![Scene {
                    name: "modo noche".into(),
                    actions: vec![SceneAction::device("luz pasillo", false)],
                    ..Scene::default()
                }],
            },
            devices: vec![LiveDevice {
                name: "luz pasillo".into(),
                state: Some("ON".into()),
                ..LiveDevice::default()
            }],
        }
    }

    fn slot() -> DomoticsSlot {
        Arc::new(tokio::sync::RwLock::new(None))
    }

    fn control(text: &str) -> ClauseMatch {
        ControlDevice::new(slot()).match_clause(&split_clauses(text).remove(0), &ctx())
    }

    fn args(found: ClauseMatch) -> ControlArgs {
        match found {
            ClauseMatch::Call(json) => serde_json::from_str(&json).expect("args"),
            other => panic!("expected a call, got {other:?}"),
        }
    }

    #[test]
    fn control_builds_actions_and_a_natural_reply() {
        let a = args(control("Enciende la luz del pasillo, por favor"));
        assert_eq!(
            a.actions,
            [DeviceAction {
                device: "luz pasillo".into(),
                on: true,
                backend: Backend::Zigbee
            }]
        );
        assert_eq!(a.reply, "He encendido la luz del pasillo.");

        let a = args(control("apaga todas las luces"));
        assert_eq!(
            a.actions,
            [DeviceAction {
                device: "luz pasillo".into(),
                on: false,
                backend: Backend::Zigbee
            }]
        );

        // Lead-in text before a colon is its own clause, not part of the reply.
        let clauses = split_clauses("Dime una cosa: enciende la luz del pasillo");
        let found = ControlDevice::new(slot()).match_clause(&clauses[1], &ctx());
        assert_eq!(args(found).reply, "He encendido la luz del pasillo.");

        let a = args(control("activa el modo noche"));
        assert_eq!(a.reply, "He activado el modo noche.");
        assert!(matches!(
            control("desactiva el modo noche"),
            ClauseMatch::Invalid(_)
        ));
        assert_eq!(control("enciende la cocina"), ClauseMatch::NoMatch);
        assert_eq!(control("la luz del pasillo"), ClauseMatch::NoMatch);
    }

    #[test]
    fn outcome_names_each_kind_of_problem() {
        let ok = |n: &str| (n.to_string(), Ok(()));
        let err = |n: &str, e: SetError| (n.to_string(), Err(e));
        let wait = std::time::Duration::from_secs(3);
        // All good: the routine's reply, or silence.
        assert_eq!(
            plain(outcome_reply(
                Some("¡Buenas noches!"),
                &[],
                &[ok("salon"), ok("cocina")]
            )),
            "¡Buenas noches!"
        );
        assert_eq!(plain(outcome_reply(None, &[], &[ok("salon")])), "");
        // Some devices fail: the reply still runs, then what went wrong.
        assert_eq!(
            plain(outcome_reply(
                Some("¡Buenas noches!"),
                &[],
                &[
                    ok("salon"),
                    err("cocina", SetError::NoReply(wait)),
                    err("patio", SetError::Offline)
                ]
            )),
            "¡Buenas noches! «patio» está desconectado. «cocina» no me ha contestado."
        );
        // Nothing switched: no reply pretending it worked.
        assert_eq!(
            plain(outcome_reply(
                Some("¡Buenas noches!"),
                &[],
                &[
                    err("salon", SetError::Unreachable),
                    err("cocina", SetError::Unreachable)
                ]
            )),
            "No he podido llegar a «salon» y «cocina»: la domótica no está en marcha ahora mismo."
        );
        assert_eq!(
            plain(outcome_reply(
                None,
                &[],
                &[
                    err("a", SetError::NoReply(wait)),
                    err("b", SetError::NoReply(wait)),
                    err("c", SetError::Failed(anyhow::anyhow!("boom"))),
                ]
            )),
            "«a» y «b» no me han contestado. No he podido cambiar «c»."
        );
    }

    #[test]
    fn wifi_devices_without_a_backend_are_explained() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            plain(wifi_pending_reply(None, &names(&["enchufe monitor"]))),
            "Todavía no sé controlar «enchufe monitor»: los dispositivos wifi aún no están conectados a BMO."
        );
        assert_eq!(
            plain(wifi_pending_reply(
                Some("He encendido el despacho."),
                &names(&["a", "b", "c"])
            )),
            "He encendido el despacho. «a», «b» y «c» no: los dispositivos wifi todavía no los sé controlar."
        );
        assert_eq!(wifi_pending_reply(Some("Hecho."), &[]), "Hecho.");
        assert_eq!(wifi_pending_reply(None, &[]), "");
    }

    #[tokio::test]
    async fn wifi_only_orders_answer_even_without_domotics() {
        let tool = ControlDevice::new(slot());
        let args = ControlArgs {
            actions: vec![DeviceAction {
                device: "ventilador".into(),
                on: true,
                backend: Backend::Wifi,
            }],
            reply: "He encendido el ventilador.".into(),
            speak: false,
            on_pi: false,
            volume: None,
        };
        let reply = tool
            .execute(&serde_json::to_string(&args).expect("json"))
            .await
            .expect("not an error");
        assert!(
            plain(reply.clone()).starts_with("Todavía no sé controlar «ventilador»"),
            "{reply}"
        );
    }

    #[tokio::test]
    async fn device_orders_are_silent_unless_a_routine_sets_a_reply() {
        let tool = ControlDevice::new(slot());
        let a = args(control("activa el modo noche"));
        assert!(!a.speak, "a scene without its own reply is silent");
        let silent = ControlArgs {
            actions: vec![],
            reply: "He activado algo.".into(),
            speak: false,
            on_pi: false,
            volume: None,
        };
        assert_eq!(
            tool.execute(&serde_json::to_string(&silent).expect("json"))
                .await
                .expect("ok"),
            ""
        );
        let said = ControlArgs {
            speak: true,
            reply: "¡Buenas noches!".into(),
            ..silent
        };
        assert_eq!(
            tool.execute(&serde_json::to_string(&said).expect("json"))
                .await
                .expect("ok"),
            "¡Buenas noches!"
        );
    }

    #[tokio::test]
    async fn pi_replies_are_said_on_the_pi_not_answered() {
        let (pi_voice, mut queue) = tokio::sync::mpsc::unbounded_channel();
        let tool = ControlDevice::new(slot()).with_pi_voice(pi_voice);
        let on_pi = ControlArgs {
            actions: vec![],
            reply: "¡A dormir!".into(),
            speak: true,
            on_pi: true,
            volume: None,
        };
        assert_eq!(
            tool.execute(&serde_json::to_string(&on_pi).expect("json"))
                .await
                .expect("ok"),
            ""
        );
        assert_eq!(queue.try_recv().ok().as_deref(), Some("¡A dormir!"));

        // Problems still go back to whoever asked.
        let wifi = ControlArgs {
            actions: vec![DeviceAction {
                device: "ventilador".into(),
                on: true,
                backend: Backend::Wifi,
            }],
            ..on_pi.clone()
        };
        let reply = tool
            .execute(&serde_json::to_string(&wifi).expect("json"))
            .await
            .expect("ok");
        assert!(
            plain(reply.clone()).starts_with("Todavía no sé controlar «ventilador»"),
            "{reply}"
        );
        assert_eq!(queue.try_recv().ok().as_deref(), Some("¡A dormir!"));

        // Without the Pi voice (or with "where you talk") it is answered.
        let plain_tool = ControlDevice::new(slot());
        let reply = plain_tool
            .execute(&serde_json::to_string(&on_pi).expect("json"))
            .await
            .expect("ok");
        assert_eq!(reply, "¡A dormir!");
    }

    #[test]
    fn status_matches_questions_not_orders() {
        let tool = DeviceStatus::new(slot());
        let check = |text: &str| tool.match_clause(&split_clauses(text).remove(0), &ctx());
        assert!(matches!(
            check("¿Está encendida la luz del pasillo?"),
            ClauseMatch::Call(_)
        ));
        assert!(matches!(
            check("qué dispositivos tienes"),
            ClauseMatch::Call(_)
        ));
        assert_eq!(check("enciende la luz del pasillo"), ClauseMatch::NoMatch);
        assert_eq!(check("está encendida la cocina"), ClauseMatch::NoMatch);
    }

    #[test]
    fn status_reply_agrees_with_the_question() {
        let live = vec![
            DeviceInfo {
                name: "luz pasillo".into(),
                state: Some("OFF".into()),
                source: Default::default(),
                kind_hint: None,
                uid: None,
                reachable: true,
            },
            DeviceInfo {
                name: "lampara".into(),
                state: Some("ON".into()),
                source: Default::default(),
                kind_hint: None,
                uid: None,
                reachable: true,
            },
        ];
        let one = StatusArgs {
            devices: vec!["luz pasillo".into()],
            spoken: "la luz del pasillo".into(),
            feminine: true,
            plural: false,
        };
        assert_eq!(
            status_reply(&one, &live),
            "La luz del pasillo está apagada."
        );
        let both = StatusArgs {
            devices: vec!["luz pasillo".into(), "lampara".into()],
            spoken: "todas las luces".into(),
            feminine: true,
            plural: true,
        };
        assert_eq!(
            status_reply(&both, &live),
            "Encendidos: lampara. Apagados: luz pasillo."
        );
        let list = StatusArgs {
            devices: vec![],
            spoken: String::new(),
            feminine: false,
            plural: true,
        };
        assert_eq!(
            status_reply(&list, &live),
            "Conozco 2 dispositivos: luz pasillo, lampara."
        );
        let unknown = StatusArgs {
            devices: vec!["otra".into()],
            spoken: "la otra".into(),
            feminine: true,
            plural: false,
        };
        assert!(plain(status_reply(&unknown, &live)).starts_with("No sé cómo está"));
    }
}
