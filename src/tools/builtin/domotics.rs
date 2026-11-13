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

use crate::tools::commands::{Backend, Clause, ClauseMatch, DomoticsSlot, ResolveContext, Target, Verb};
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
}

/// Turns devices, rooms and scenes on and off.
pub struct ControlDevice {
    domotics: DomoticsSlot,
}

impl ControlDevice {
    /// Tool that switches devices through `domotics` (filled at startup).
    pub fn new(domotics: DomoticsSlot) -> Self {
        Self { domotics }
    }
}

/// Words removed from a clause to keep only what it points at.
const COURTESY: &[&str] = &["por", "favor", "porfa", "porfi", "bmo", "bimo", "oye", "ahora", "ya", "me", "puedes", "podrias"];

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
        let Some(verb) = clause.verb else { return ClauseMatch::NoMatch };
        let targets = ctx.targets(clause);
        if targets.is_empty() {
            return ClauseMatch::NoMatch;
        }
        let on = verb == Verb::On;
        let mut actions: Vec<DeviceAction> = Vec::new();
        let mut push = |device: &str, on: bool| {
            actions.retain(|a| a.device != device);
            actions.push(DeviceAction { device: device.to_string(), on, backend: ctx.backend_of(device) });
        };
        let mut scene = false;
        let mut scene_reply: Option<String> = None;
        for target in &targets {
            match target {
                Target::Invalid(reason) => return ClauseMatch::Invalid(reason.clone()),
                Target::Device { name, .. } => push(name, on),
                Target::Room { name, devices } => {
                    if devices.is_empty() {
                        return ClauseMatch::Invalid(format!("En «{name}» no hay ningún dispositivo todavía."));
                    }
                    devices.iter().for_each(|d| push(d, on));
                }
                Target::Group { devices, .. } => devices.iter().for_each(|d| push(d, on)),
                Target::All => {
                    let names = ctx.device_names();
                    if names.is_empty() {
                        return ClauseMatch::Invalid("No conozco ningún dispositivo todavía.".into());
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
                        found.actions.iter().for_each(|a| push(&a.device, a.on));
                        if targets.len() == 1 {
                            scene_reply = found.reply.clone();
                        }
                    }
                }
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
        let args = ControlArgs { actions, reply, speak };
        match serde_json::to_string(&args) {
            Ok(json) => ClauseMatch::Call(json),
            Err(error) => {
                tracing::warn!(%error, "control_device: could not encode arguments");
                ClauseMatch::NoMatch
            }
        }
    }

    async fn execute(&self, args: &str) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError { name: self.name().into(), source };
        let args: ControlArgs = serde_json::from_str(args).map_err(|e| fail(e.into()))?;
        let done = args.speak.then_some(args.reply.as_str());
        if args.actions.is_empty() {
            // A routine that only answers.
            return Ok(done.unwrap_or_default().to_string());
        }
        let domotics = self.domotics.read().await.clone();
        // Wi-Fi devices can be catalogued before BMO can reach them: skip
        // them and say so instead of failing the whole order.
        let wifi_ready = domotics.as_ref().is_some_and(|d| d.has_wifi_backend());
        let (skipped, runnable): (Vec<&DeviceAction>, Vec<&DeviceAction>) =
            args.actions.iter().partition(|a| a.backend == Backend::Wifi && !wifi_ready);
        let skipped: Vec<String> = skipped.into_iter().map(|a| a.device.clone()).collect();
        if !skipped.is_empty() {
            tracing::info!(devices = ?skipped, "no Wi-Fi backend; skipping Wi-Fi devices");
        }
        if runnable.is_empty() {
            return Ok(wifi_pending_reply(done, &skipped));
        }
        let domotics = domotics.ok_or_else(|| fail(anyhow::anyhow!("domotics is not connected")))?;
        let mut failed = Vec::new();
        for action in runnable {
            let result = match action.backend {
                Backend::Zigbee => domotics.set(&action.device, action.on).await,
                Backend::Wifi => domotics.set_wifi(&action.device, action.on).await,
            };
            if let Err(error) = result {
                tracing::warn!(device = %action.device, "device command failed: {error:#}");
                failed.push(action.device.clone());
            }
        }
        if failed.is_empty() {
            Ok(wifi_pending_reply(done, &skipped))
        } else {
            Err(fail(anyhow::anyhow!("failed devices: {}", failed.join(", "))))
        }
    }

    fn user_facing_summary(&self, _user_message: &str, result: &str) -> Option<String> {
        Some(result.to_string())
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
pub fn wifi_pending_reply(done: Option<&str>, skipped: &[String]) -> String {
    match (done, skipped.is_empty()) {
        (None, true) => String::new(),
        (Some(done), true) => done.to_string(),
        (Some(done), false) => format!(
            "{done} {} no: los dispositivos wifi todavía no los sé controlar.",
            quoted_list(skipped)
        ),
        (None, _) => format!(
            "Todavía no sé controlar {}: los dispositivos wifi aún no están conectados a BMO.",
            quoted_list(skipped)
        ),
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
    "encendida", "encendido", "encendidas", "encendidos", "apagada", "apagado", "apagadas", "apagados",
    "prendida", "prendido",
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
            return encode(StatusArgs { devices: Vec::new(), spoken: String::new(), feminine: false, plural: true });
        }
        let asks_state = clause.words().any(|w| STATE_WORDS.contains(&w))
            || clause.has("como esta")
            || clause.has("como estan")
            || clause.has("estado de");
        if !asks_state || !clause.words().any(|w| QUERY_WORDS.contains(&w) || w == "estado") {
            return ClauseMatch::NoMatch;
        }
        let mut devices: Vec<String> = Vec::new();
        for target in ctx.targets(clause) {
            match target {
                Target::Device { name, .. } => devices.push(name),
                Target::Room { devices: room, .. } | Target::Group { devices: room, .. } => devices.extend(room),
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
                !STATE_WORDS.contains(&key.as_str()) && !QUERY_WORDS.contains(&key.as_str()) && key != "como"
            })
            .collect::<Vec<_>>()
            .join(" ");
        let words: Vec<&str> = clause.words().collect();
        let feminine = words.iter().any(|w| matches!(*w, "la" | "las" | "encendida" | "encendidas" | "apagada" | "apagadas" | "prendida"));
        let plural = devices.len() > 1 || words.iter().any(|w| matches!(*w, "las" | "los" | "estan" | "siguen"));
        encode(StatusArgs { devices, spoken, feminine, plural })
    }

    async fn execute(&self, args: &str) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError { name: self.name().into(), source };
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
                live.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ")
            ),
        };
    }
    let state = |name: &str| live.iter().find(|d| d.name == name).and_then(|d| d.state.as_deref());
    if args.devices.len() == 1 || args.devices.iter().all(|d| state(d) == state(&args.devices[0])) {
        let adjective = match state(&args.devices[0]) {
            Some(s) if s.eq_ignore_ascii_case("on") => "encendid",
            Some(s) if s.eq_ignore_ascii_case("off") => "apagad",
            _ => {
                return format!("No sé cómo está {}: no me ha llegado su estado.", args.spoken);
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
        if names.is_empty() { "ninguno".to_string() } else { names.join(", ") }
    };
    format!("Encendidos: {}. Apagados: {}.", list("on"), list("off"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domotics::DeviceInfo;
    use crate::tools::commands::catalog::{Catalog, DeviceEntry, Room, Scene, SceneAction};
    use crate::tools::commands::{LiveDevice, split_clauses};
    use std::sync::Arc;

    fn ctx() -> ResolveContext {
        ResolveContext {
            catalog: Catalog {
                rooms: vec![Room { name: "pasillo".into(), aliases: vec![] }],
                devices: vec![DeviceEntry { name: "luz pasillo".into(), room: Some("pasillo".into()), ..DeviceEntry::default() }],
                scenes: vec![Scene {
                    name: "modo noche".into(),
                    actions: vec![SceneAction { device: "luz pasillo".into(), on: false }],
                    ..Scene::default()
                }],
            },
            devices: vec![LiveDevice { name: "luz pasillo".into(), state: Some("ON".into()) }],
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
        assert_eq!(a.actions, [DeviceAction { device: "luz pasillo".into(), on: true, backend: Backend::Zigbee }]);
        assert_eq!(a.reply, "He encendido la luz del pasillo.");

        let a = args(control("apaga todas las luces"));
        assert_eq!(a.actions, [DeviceAction { device: "luz pasillo".into(), on: false, backend: Backend::Zigbee }]);

        // Lead-in text before a colon is its own clause, not part of the reply.
        let clauses = split_clauses("Dime una cosa: enciende la luz del pasillo");
        let found = ControlDevice::new(slot()).match_clause(&clauses[1], &ctx());
        assert_eq!(args(found).reply, "He encendido la luz del pasillo.");

        let a = args(control("activa el modo noche"));
        assert_eq!(a.reply, "He activado el modo noche.");
        assert!(matches!(control("desactiva el modo noche"), ClauseMatch::Invalid(_)));
        assert_eq!(control("enciende la cocina"), ClauseMatch::NoMatch);
        assert_eq!(control("la luz del pasillo"), ClauseMatch::NoMatch);
    }

    #[test]
    fn wifi_devices_without_a_backend_are_explained() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            wifi_pending_reply(None, &names(&["enchufe monitor"])),
            "Todavía no sé controlar «enchufe monitor»: los dispositivos wifi aún no están conectados a BMO."
        );
        assert_eq!(
            wifi_pending_reply(Some("He encendido el despacho."), &names(&["a", "b", "c"])),
            "He encendido el despacho. «a», «b» y «c» no: los dispositivos wifi todavía no los sé controlar."
        );
        assert_eq!(wifi_pending_reply(Some("Hecho."), &[]), "Hecho.");
        assert_eq!(wifi_pending_reply(None, &[]), "");
    }

    #[tokio::test]
    async fn wifi_only_orders_answer_even_without_domotics() {
        let tool = ControlDevice::new(slot());
        let args = ControlArgs {
            actions: vec![DeviceAction { device: "ventilador".into(), on: true, backend: Backend::Wifi }],
            reply: "He encendido el ventilador.".into(),
            speak: false,
        };
        let reply = tool.execute(&serde_json::to_string(&args).expect("json")).await.expect("not an error");
        assert!(reply.starts_with("Todavía no sé controlar «ventilador»"), "{reply}");
    }

    #[tokio::test]
    async fn device_orders_are_silent_unless_a_routine_sets_a_reply() {
        let tool = ControlDevice::new(slot());
        let a = args(control("activa el modo noche"));
        assert!(!a.speak, "a scene without its own reply is silent");
        let silent = ControlArgs { actions: vec![], reply: "He activado algo.".into(), speak: false };
        assert_eq!(tool.execute(&serde_json::to_string(&silent).expect("json")).await.expect("ok"), "");
        let said = ControlArgs { speak: true, reply: "¡Buenas noches!".into(), ..silent };
        assert_eq!(tool.execute(&serde_json::to_string(&said).expect("json")).await.expect("ok"), "¡Buenas noches!");
    }

    #[test]
    fn status_matches_questions_not_orders() {
        let tool = DeviceStatus::new(slot());
        let check = |text: &str| tool.match_clause(&split_clauses(text).remove(0), &ctx());
        assert!(matches!(check("¿Está encendida la luz del pasillo?"), ClauseMatch::Call(_)));
        assert!(matches!(check("qué dispositivos tienes"), ClauseMatch::Call(_)));
        assert_eq!(check("enciende la luz del pasillo"), ClauseMatch::NoMatch);
        assert_eq!(check("está encendida la cocina"), ClauseMatch::NoMatch);
    }

    #[test]
    fn status_reply_agrees_with_the_question() {
        let live = vec![
            DeviceInfo { name: "luz pasillo".into(), state: Some("OFF".into()) },
            DeviceInfo { name: "lampara".into(), state: Some("ON".into()) },
        ];
        let one = StatusArgs { devices: vec!["luz pasillo".into()], spoken: "la luz del pasillo".into(), feminine: true, plural: false };
        assert_eq!(status_reply(&one, &live), "La luz del pasillo está apagada.");
        let both = StatusArgs { devices: vec!["luz pasillo".into(), "lampara".into()], spoken: "todas las luces".into(), feminine: true, plural: true };
        assert_eq!(status_reply(&both, &live), "Encendidos: lampara. Apagados: luz pasillo.");
        let list = StatusArgs { devices: vec![], spoken: String::new(), feminine: false, plural: true };
        assert_eq!(status_reply(&list, &live), "Conozco 2 dispositivos: luz pasillo, lampara.");
        let unknown = StatusArgs { devices: vec!["otra".into()], spoken: "la otra".into(), feminine: true, plural: false };
        assert!(status_reply(&unknown, &live).starts_with("No sé cómo está"));
    }
}
