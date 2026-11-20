//! User-editable catalogue of rooms, devices and routines.
//!
//! The catalogue is what lets "enciende el salón" mean two Zigbee lights
//! and "el interruptor del despacho" one particular switch:
//!
//! - **Rooms** ([`Room`]) have a name and aliases. A device belongs to at
//!   most one room ([`DeviceEntry::room`]).
//! - **Devices** ([`DeviceEntry`]) keep their Zigbee2MQTT friendly name (or,
//!   for Wi-Fi devices, the name their backend knows) and gain spoken
//!   aliases, a room, a [`DeviceKind`] and a [`Backend`].
//! - **Routines** ([`Scene`], called "rutinas" in the UI) are named lists of
//!   on/off actions. They run with "activa …", or by saying one of their
//!   trigger phrases exactly ([`Scene::phrases`], see [`super::patterns`]),
//!   and may carry their own spoken reply.
//!
//! It is persisted as JSON (`data/comandos.json`, edited from the web page
//! `/rutinas`) and validated so that every spoken phrase points to exactly
//! one thing. Files from before rooms were an entity (rooms only as text
//! on each device) are migrated on load.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Mutex, watch};

use super::patterns::{self, PatternError};
use crate::tools::intents::normalize;

/// Default location of the catalogue file.
pub const DEFAULT_CATALOG_PATH: &str = "data/comandos.json";
const MAX_CATALOG_BYTES: u64 = 256 * 1024;
const MAX_NAME_CHARS: usize = 60;
const MAX_ALIASES: usize = 20;
const MAX_SCENES: usize = 100;
const MAX_DEVICES: usize = 200;
const MAX_SCENE_ACTIONS: usize = 50;
const MAX_ROOMS: usize = 50;
const MAX_TRIGGER_PATTERNS: usize = 20;
const MAX_REPLY_CHARS: usize = 300;
/// Most time triggers, and most device triggers, per routine.
const MAX_TRIGGERS: usize = 8;

/// Phrases with a fixed meaning ("every device") that no entry may take.
pub const RESERVED_PHRASES: &[&str] = &[
    "todo",
    "todos",
    "todas",
    "todas las luces",
    "todos los dispositivos",
    "las luces",
];

/// Errors from loading, validating or saving the catalogue.
#[derive(Debug, Error)]
pub enum CatalogError {
    /// The requested change would leave the catalogue inconsistent. The
    /// message is in Spanish because it is shown to the user as is.
    #[error("{0}")]
    Invalid(String),
    /// The entry to change or delete does not exist.
    #[error("no existe «{0}»")]
    NotFound(String),
    /// Reading or writing the file failed.
    #[error("catalog I/O failed: {0}")]
    Io(#[from] std::io::Error),
    /// The file is not valid JSON for a catalogue.
    #[error("catalog JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<PatternError> for CatalogError {
    fn from(error: PatternError) -> Self {
        CatalogError::Invalid(error.to_string())
    }
}

/// What kind of thing a device is, so "el interruptor del despacho" or
/// "apaga las luces" can pick devices by type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    /// A bulb or lamp ("luz", "lámpara", "bombilla").
    Light,
    /// A wall switch, usually driving a light ("interruptor").
    Switch,
    /// A smart plug ("enchufe"); whatever is plugged in is named by alias.
    Plug,
    /// Anything else (fan, blind…). Never included in "las luces".
    Other,
}

impl DeviceKind {
    /// Every kind, in the order the UI lists them.
    pub const ALL: [DeviceKind; 4] = [
        DeviceKind::Light,
        DeviceKind::Switch,
        DeviceKind::Plug,
        DeviceKind::Other,
    ];

    /// Normalized words that name this kind, singular first.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            DeviceKind::Light => &[
                "luz",
                "lampara",
                "bombilla",
                "foco",
                "luces",
                "lamparas",
                "bombillas",
                "focos",
            ],
            DeviceKind::Switch => &["interruptor", "interruptores"],
            DeviceKind::Plug => &["enchufe", "enchufes"],
            DeviceKind::Other => &[],
        }
    }

    /// Whether `word` (normalized) is a plural of this kind's words.
    pub fn is_plural_word(self, word: &str) -> bool {
        self.words().contains(&word) && word.ends_with('s')
    }

    /// Kind named by a normalized word, if any.
    pub fn from_word(word: &str) -> Option<DeviceKind> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.words().contains(&word))
    }
}

/// How BMO reaches a device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Local Zigbee2MQTT; `name` is the friendly name.
    #[default]
    Zigbee,
    /// A Wi-Fi device; `name` is the name its cloud backend knows.
    Wifi,
}

impl Backend {
    /// Whether this is the default backend (used to keep JSON short).
    pub fn is_zigbee(&self) -> bool {
        *self == Backend::Zigbee
    }
}

/// A room of the house.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    /// Name as spoken ("despacho").
    pub name: String,
    /// Other ways to call it ("estudio", "oficina").
    #[serde(default)]
    pub aliases: Vec<String>,
}
/// Extra names, room, kind and backend of one device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEntry {
    /// Zigbee2MQTT friendly name (what MQTT topics use), or the Wi-Fi
    /// backend's name for the device.
    pub name: String,
    /// Its own name in BMO («Luz pasillo»): what the web shows and the
    /// first name BMO understands, for devices whose backend name is
    /// generic ("Outlet_2 (11)"). `None` shows `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Other ways to call it ("monitor", "luz de la entrada").
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Name of the [`Room`] it belongs to ("salón"); devices sharing a
    /// room are switched together by "enciende el salón".
    #[serde(default)]
    pub room: Option<String>,
    /// What it is; `None` until the user says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<DeviceKind>,
    /// How to reach it.
    #[serde(default, skip_serializing_if = "Backend::is_zigbee")]
    pub backend: Backend,
    /// The backend's stable id for the device (Matter's UniqueID), saved
    /// with the entry so it follows the device when its `name` changes
    /// ([`Catalog::follow_renames`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

impl DeviceEntry {
    /// Every phrase that names it besides `name`: its label, then aliases.
    pub fn phrases(&self) -> impl Iterator<Item = &String> {
        self.label.iter().chain(&self.aliases)
    }
}

/// One step of a scene: one device, every light / every plug, or BMO's
/// own volume.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneAction {
    /// Zigbee2MQTT friendly name of the device; empty when `all` is set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    /// "Todas las luces" / "Todos los enchufes": every device of that
    /// group when the routine runs, so devices added later are included.
    /// Only [`DeviceKind::Light`] (lights and switches, like "apaga las
    /// luces"; never untyped devices) and [`DeviceKind::Plug`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<DeviceKind>,
    /// With `all`: devices of the group left out ("todas menos la
    /// lámpara"). Devices added later are still included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<String>,
    /// Whether the scene turns it on (`true`) or off.
    #[serde(default)]
    pub on: bool,
    /// Set the volume of BMO's speaker (the Pi) to this percent instead
    /// of switching a device ("Regular el volumen"). It runs before the
    /// device orders, so the routine's reply is heard at the new level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u8>,
}

impl SceneAction {
    /// Switch one device.
    pub fn device(device: impl Into<String>, on: bool) -> Self {
        Self {
            device: device.into(),
            all: None,
            except: Vec::new(),
            on,
            volume: None,
        }
    }

    /// Set BMO's volume to `percent`.
    pub fn volume(percent: u8) -> Self {
        Self {
            volume: Some(percent),
            ..Self::default()
        }
    }
}

/// Where a routine's own reply is heard ("Escucha a BMO desde").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeakOn {
    /// Where the order came from: the web page, Telegram or the Pi's
    /// microphone. A routine that runs by itself has no such place and
    /// speaks on the Pi.
    #[default]
    Source,
    /// Always the Pi's speaker, wherever the order came from.
    Pi,
}

impl SpeakOn {
    fn is_source(&self) -> bool {
        *self == SpeakOn::Source
    }
}

/// "At this time" trigger of a routine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// Local time, `HH:MM`.
    pub at: String,
    /// Days it applies, 1 = Monday … 7 = Sunday; empty means every day.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<u8>,
}

impl Schedule {
    /// Whether it fires at local `time` (to the minute) on ISO `weekday`
    /// (1 = Monday).
    pub fn fires_at(&self, time: chrono::NaiveTime, weekday: u8) -> bool {
        use chrono::Timelike;
        let Some(at) = crate::settings::parse_hhmm(&self.at) else {
            return false;
        };
        at.hour() == time.hour()
            && at.minute() == time.minute()
            && (self.days.is_empty() || self.days.contains(&weekday))
    }
}

/// "When this device turns on/off" trigger of a routine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTrigger {
    /// Zigbee2MQTT friendly name of the device.
    pub device: String,
    /// Fires when it turns on (`true`) or off.
    pub on: bool,
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// A named group of actions run together ("modo noche"); a "rutina" in
/// the UI.
///
/// It runs on "activa <name>" and on its triggers, like an Alexa routine:
/// saying one of its phrases, a time of day, or a device turning on or
/// off. A routine may have several triggers of each kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    /// Scene name as spoken after "activa".
    pub name: String,
    /// Other names for it.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Trigger patterns: saying one of their phrases exactly runs the
    /// routine, with no verb needed ("buenas noches [bmo]"). Syntax in
    /// [`super::patterns`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phrases: Vec<String>,
    /// What BMO says when it runs; a generic confirmation when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// Actions, run in order. May be empty when there is a `reply`: then
    /// the routine is a fixed answer to its phrases.
    #[serde(default)]
    pub actions: Vec<SceneAction>,
    /// Off: its triggers (phrases, times, devices) are ignored. "activa
    /// <name>" still runs it, since that is an explicit order.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Times of day it runs by itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<Schedule>,
    /// Device changes that run it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_triggers: Vec<DeviceTrigger>,
    /// Where its `reply` is heard.
    #[serde(default, skip_serializing_if = "SpeakOn::is_source")]
    pub speak_on: SpeakOn,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            name: String::new(),
            aliases: Vec::new(),
            phrases: Vec::new(),
            reply: None,
            actions: Vec::new(),
            enabled: true,
            schedules: Vec::new(),
            device_triggers: Vec::new(),
            speak_on: SpeakOn::Source,
        }
    }
}

/// The whole catalogue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Rooms.
    #[serde(default)]
    pub rooms: Vec<Room>,
    /// Per-device aliases, rooms, kinds and backends.
    #[serde(default)]
    pub devices: Vec<DeviceEntry>,
    /// Scenes (routines).
    #[serde(default)]
    pub scenes: Vec<Scene>,
}

impl Catalog {
    /// Entry for the device `name`, if it has one.
    pub fn device(&self, name: &str) -> Option<&DeviceEntry> {
        self.devices.iter().find(|d| d.name == name)
    }

    /// The room called `name` (compared normalized).
    pub fn room(&self, name: &str) -> Option<&Room> {
        let key = normalize(name);
        self.rooms.iter().find(|r| normalize(&r.name) == key)
    }

    /// Entries whose device came back under another name (Matter labels
    /// clash or endpoints get renumbered) follow it: `live` is every
    /// device reported now as (name, stable id). An entry moves when its
    /// name is gone, its `uid` matches a live device, and that device has
    /// no entry yet; routine actions and triggers are renamed with it.
    /// Returns the renames made, as (old, new).
    pub fn follow_renames(&mut self, live: &[(String, Option<String>)]) -> Vec<(String, String)> {
        let mut renames = Vec::new();
        for i in 0..self.devices.len() {
            let entry = &self.devices[i];
            let Some(uid) = entry.uid.as_deref() else { continue };
            if live.iter().any(|(name, _)| *name == entry.name) {
                continue;
            }
            let Some((new_name, _)) = live.iter().find(|(_, id)| id.as_deref() == Some(uid)) else { continue };
            if self.devices.iter().any(|d| d.name == *new_name) {
                continue;
            }
            renames.push((entry.name.clone(), new_name.clone()));
            self.devices[i].name = new_name.clone();
        }
        for (old, new) in &renames {
            for scene in &mut self.scenes {
                for action in &mut scene.actions {
                    if action.device == *old {
                        action.device = new.clone();
                    }
                    for except in &mut action.except {
                        if except == old {
                            *except = new.clone();
                        }
                    }
                }
                for trigger in &mut scene.device_triggers {
                    if trigger.device == *old {
                        trigger.device = new.clone();
                    }
                }
            }
        }
        renames
    }

    /// Names of the devices in room `name`, in catalogue order.
    pub fn devices_in(&self, name: &str) -> Vec<String> {
        let key = normalize(name);
        self.devices
            .iter()
            .filter(|d| d.room.as_deref().is_some_and(|r| normalize(r) == key))
            .map(|d| d.name.clone())
            .collect()
    }

    /// Create a [`Room`] for every room a device names that has none.
    /// Catalogues saved before rooms were an entity only have the text on
    /// each device. Returns whether anything changed.
    pub fn adopt_device_rooms(&mut self) -> bool {
        let mut changed = false;
        for index in 0..self.devices.len() {
            let Some(room) = self.devices[index].room.clone() else {
                continue;
            };
            match self.room(&room) {
                // Use the room's own spelling everywhere.
                Some(existing) if existing.name != room => {
                    self.devices[index].room = Some(existing.name.clone());
                    changed = true;
                }
                Some(_) => {}
                None => {
                    self.rooms.push(Room {
                        name: room,
                        aliases: Vec::new(),
                    });
                    changed = true;
                }
            }
        }
        changed
    }

    /// Every trigger phrase (expanded and [`patterns::strip_wrappers`]ed)
    /// of the enabled scenes, with the index of its scene. Patterns that do
    /// not expand are skipped; [`Catalog::validate`] reports them.
    pub fn trigger_phrases(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        for (index, scene) in self.scenes.iter().enumerate().filter(|(_, s)| s.enabled) {
            for pattern in &scene.phrases {
                for phrase in patterns::expand(pattern).unwrap_or_default() {
                    out.push((patterns::strip_wrappers(&phrase), index));
                }
            }
        }
        out
    }

    /// Check sizes, empty names and phrase collisions.
    ///
    /// `known_devices` are the device names scene actions may refer to
    /// (catalogue entries plus devices Zigbee2MQTT reports right now);
    /// pass `None` to skip that check (when loading from disk, before
    /// Zigbee has reported anything).
    pub fn validate(&self, known_devices: Option<&[String]>) -> Result<(), CatalogError> {
        if self.devices.len() > MAX_DEVICES {
            return Err(invalid(format!("como mucho {MAX_DEVICES} dispositivos")));
        }
        if self.scenes.len() > MAX_SCENES {
            return Err(invalid(format!("como mucho {MAX_SCENES} rutinas")));
        }
        if self.rooms.len() > MAX_ROOMS {
            return Err(invalid(format!("como mucho {MAX_ROOMS} estancias")));
        }

        // Every spoken phrase → what it names.
        let mut phrases: HashMap<String, String> = HashMap::new();
        let mut claim = |phrase: &str, owner: String| -> Result<(), CatalogError> {
            let key = check_phrase(phrase)?;
            if RESERVED_PHRASES.contains(&key.as_str()) {
                return Err(invalid(format!(
                    "«{phrase}» está reservado para «todos los dispositivos»"
                )));
            }
            if let Some(previous) = phrases.get(&key) {
                if *previous != owner {
                    return Err(invalid(format!("«{phrase}» ya se usa para {previous}")));
                }
                return Ok(());
            }
            phrases.insert(key, owner);
            Ok(())
        };

        let mut seen_rooms = std::collections::HashSet::new();
        for room in &self.rooms {
            if !seen_rooms.insert(normalize(&room.name)) {
                return Err(invalid(format!(
                    "la estancia «{}» está repetida",
                    room.name
                )));
            }
            if room.aliases.len() > MAX_ALIASES {
                return Err(invalid(format!(
                    "como mucho {MAX_ALIASES} alias por estancia"
                )));
            }
            let owner = format!("la estancia «{}»", room.name);
            claim(&room.name, owner.clone())?;
            for alias in &room.aliases {
                claim(alias, owner.clone())?;
            }
        }

        let mut seen_devices = std::collections::HashSet::new();
        for device in &self.devices {
            if !seen_devices.insert(device.name.as_str()) {
                return Err(invalid(format!(
                    "el dispositivo «{}» está repetido",
                    device.name
                )));
            }
            if device.aliases.len() > MAX_ALIASES {
                return Err(invalid(format!(
                    "como mucho {MAX_ALIASES} alias por dispositivo"
                )));
            }
            let owner = format!("el dispositivo «{}»", device.label.as_ref().unwrap_or(&device.name));
            claim(&device.name, owner.clone())?;
            for phrase in device.phrases() {
                claim(phrase, owner.clone())?;
            }
            if let Some(room) = &device.room {
                if self.room(room).is_none() {
                    return Err(invalid(format!(
                        "el dispositivo «{}» está en «{room}», que no es una estancia",
                        device.name
                    )));
                }
            }
        }
        let mut seen_scenes = std::collections::HashSet::new();
        for scene in &self.scenes {
            if !seen_scenes.insert(normalize(&scene.name)) {
                return Err(invalid(format!("la escena «{}» está repetida", scene.name)));
            }
            if scene.aliases.len() > MAX_ALIASES {
                return Err(invalid(format!(
                    "como mucho {MAX_ALIASES} alias por escena"
                )));
            }
            if scene.actions.is_empty() && scene.reply.is_none() {
                return Err(invalid(format!(
                    "la rutina «{}» no hace nada: ponle acciones o una respuesta",
                    scene.name
                )));
            }
            if scene.phrases.len() > MAX_TRIGGER_PATTERNS {
                return Err(invalid(format!(
                    "como mucho {MAX_TRIGGER_PATTERNS} frases por rutina"
                )));
            }
            if let Some(reply) = &scene.reply {
                if reply.trim().is_empty() {
                    return Err(invalid(format!(
                        "la respuesta de «{}» está vacía",
                        scene.name
                    )));
                }
                if reply.chars().count() > MAX_REPLY_CHARS {
                    return Err(invalid(format!(
                        "la respuesta de «{}» es demasiado larga (máximo {MAX_REPLY_CHARS} caracteres)",
                        scene.name
                    )));
                }
            }
            for action in &scene.actions {
                if let Some(volume) = action.volume {
                    if volume > 100 || action.all.is_some() || !action.device.is_empty() {
                        return Err(invalid(format!(
                            "«{}»: el volumen va de 0 a 100 % y no lleva dispositivo",
                            scene.name
                        )));
                    }
                    continue;
                }
                match action.all {
                    Some(DeviceKind::Light | DeviceKind::Plug) if action.device.is_empty() => {
                        if action.except.len() > MAX_SCENE_ACTIONS {
                            return Err(invalid(format!(
                                "«{}» deja fuera demasiados dispositivos",
                                scene.name
                            )));
                        }
                    }
                    Some(_) => {
                        return Err(invalid(format!(
                            "«{}»: solo se puede elegir todas las luces o todos los enchufes",
                            scene.name
                        )));
                    }
                    None if action.device.trim().is_empty() => {
                        return Err(invalid(format!(
                            "«{}» tiene una acción sin dispositivo",
                            scene.name
                        )));
                    }
                    None if !action.except.is_empty() => {
                        return Err(invalid(format!(
                            "«{}»: solo se pueden dejar fuera dispositivos de «todas»",
                            scene.name
                        )));
                    }
                    None => {}
                }
            }
            if scene.actions.len() > MAX_SCENE_ACTIONS {
                return Err(invalid(format!(
                    "como mucho {MAX_SCENE_ACTIONS} acciones por escena"
                )));
            }
            let owner = format!("la escena «{}»", scene.name);
            claim(&scene.name, owner.clone())?;
            for alias in &scene.aliases {
                claim(alias, owner.clone())?;
            }
            if scene.schedules.len() > MAX_TRIGGERS || scene.device_triggers.len() > MAX_TRIGGERS {
                return Err(invalid(format!(
                    "como mucho {MAX_TRIGGERS} horas y {MAX_TRIGGERS} dispositivos por rutina"
                )));
            }
            for schedule in &scene.schedules {
                if crate::settings::parse_hhmm(&schedule.at).is_none() {
                    return Err(invalid(format!(
                        "«{}» no es una hora válida en «{}»",
                        schedule.at, scene.name
                    )));
                }
                if schedule.days.iter().any(|d| !(1..=7).contains(d)) {
                    return Err(invalid(format!(
                        "días de la semana inválidos en «{}»",
                        scene.name
                    )));
                }
            }
            if let Some(known) = known_devices {
                let devices = scene
                    .actions
                    .iter()
                    .filter(|a| a.all.is_none() && a.volume.is_none())
                    .map(|a| &a.device)
                    .chain(scene.device_triggers.iter().map(|t| &t.device));
                for device in devices {
                    if !known.iter().any(|name| name == device) {
                        return Err(invalid(format!(
                            "la rutina «{}» usa «{}», que no es un dispositivo conocido",
                            scene.name, device
                        )));
                    }
                }
            }
        }

        // Trigger phrases: each must expand and be said by one routine.
        let mut triggers: HashMap<String, String> = HashMap::new();
        for scene in &self.scenes {
            for pattern in &scene.phrases {
                if pattern.chars().count() > MAX_NAME_CHARS * 2 {
                    return Err(invalid(format!("«{pattern}» es demasiado largo")));
                }
                for phrase in patterns::expand(pattern)? {
                    let key = patterns::strip_wrappers(&phrase);
                    if key.is_empty() {
                        return Err(invalid(format!(
                            "«{pattern}» solo tiene palabras de cortesía"
                        )));
                    }
                    if let Some(previous) = triggers.get(&key) {
                        if *previous != scene.name {
                            return Err(invalid(format!(
                                "la frase «{key}» ya dispara la rutina «{previous}»"
                            )));
                        }
                    }
                    triggers.insert(key, scene.name.clone());
                }
            }
        }
        Ok(())
    }
}

fn invalid(message: String) -> CatalogError {
    CatalogError::Invalid(message)
}

/// Normalize `phrase` and reject empty or overlong ones.
fn check_phrase(phrase: &str) -> Result<String, CatalogError> {
    if phrase.chars().count() > MAX_NAME_CHARS {
        return Err(invalid(format!(
            "«{phrase}» es demasiado largo (máximo {MAX_NAME_CHARS} caracteres)"
        )));
    }
    let key = normalize(phrase);
    if key.is_empty() {
        return Err(invalid("hay un nombre vacío".to_string()));
    }
    Ok(key)
}

/// Owner of the catalogue: validates, persists and broadcasts changes.
pub struct CatalogStore {
    path: PathBuf,
    tx: watch::Sender<Catalog>,
    /// Serializes read-modify-write cycles.
    update_lock: Mutex<()>,
}

impl CatalogStore {
    /// Load from `$BMO_CATALOG_PATH` or [`DEFAULT_CATALOG_PATH`].
    pub fn load_default() -> Self {
        let path = std::env::var_os("BMO_CATALOG_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_CATALOG_PATH));
        Self::load(path)
    }

    /// Load from `path`. A missing file is an empty catalogue; an invalid
    /// one is logged and ignored (left on disk until the next save).
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let catalog = match read_catalog(&path) {
            Ok(Some(catalog)) => {
                tracing::info!(
                    path = %path.display(),
                    rooms = catalog.rooms.len(),
                    devices = catalog.devices.len(),
                    scenes = catalog.scenes.len(),
                    "command catalog loaded"
                );
                catalog
            }
            Ok(None) => {
                tracing::info!(path = %path.display(), "no command catalog file; starting empty");
                Catalog::default()
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "ignoring unreadable command catalog");
                Catalog::default()
            }
        };
        let (tx, _) = watch::channel(catalog);
        Self {
            path,
            tx,
            update_lock: Mutex::new(()),
        }
    }

    /// Receiver that sees every published change.
    pub fn subscribe(&self) -> watch::Receiver<Catalog> {
        self.tx.subscribe()
    }

    /// Snapshot of the current catalogue.
    pub fn current(&self) -> Catalog {
        self.tx.borrow().clone()
    }

    /// Apply `change` to a copy of the catalogue, validate it, persist it
    /// and publish it. Routine actions may name `known_devices` (what
    /// Zigbee2MQTT reports) or any device of the changed catalogue. On
    /// error nothing changes.
    pub async fn update(
        &self,
        known_devices: &[String],
        change: impl FnOnce(&mut Catalog) -> Result<(), CatalogError>,
    ) -> Result<Catalog, CatalogError> {
        let _guard = self.update_lock.lock().await;
        let mut next = self.current();
        change(&mut next)?;
        let mut known: Vec<String> = known_devices.to_vec();
        known.extend(next.devices.iter().map(|d| d.name.clone()));
        next.validate(Some(&known))?;
        write_catalog_atomically(&self.path, &next).await?;
        self.tx.send_replace(next.clone());
        tracing::info!(
            rooms = next.rooms.len(),
            devices = next.devices.len(),
            scenes = next.scenes.len(),
            "command catalog updated"
        );
        Ok(next)
    }

    /// Insert or replace the entry for device `entry.name`.
    pub async fn upsert_device(
        &self,
        known: &[String],
        entry: DeviceEntry,
    ) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            match catalog.devices.iter_mut().find(|d| d.name == entry.name) {
                Some(existing) => *existing = entry,
                None => catalog.devices.push(entry),
            }
            Ok(())
        })
        .await
    }

    /// Remove the entry for device `name` (its aliases, room and kind).
    /// A Wi-Fi device only exists in the catalogue, so its routine actions
    /// go too, and a routine left with nothing to do is deleted. A Zigbee
    /// device is still reported by Zigbee2MQTT, so routines keep it.
    pub async fn delete_device(
        &self,
        known: &[String],
        name: &str,
    ) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            let Some(index) = catalog.devices.iter().position(|d| d.name == name) else {
                return Err(CatalogError::NotFound(name.to_string()));
            };
            let removed = catalog.devices.remove(index);
            if removed.backend.is_zigbee() {
                return Ok(());
            }
            for scene in &mut catalog.scenes {
                scene
                    .actions
                    .retain(|a| a.all.is_some() || a.device != name);
                scene
                    .actions
                    .iter_mut()
                    .for_each(|a| a.except.retain(|d| d != name));
                scene.device_triggers.retain(|t| t.device != name);
            }
            catalog
                .scenes
                .retain(|s| !s.actions.is_empty() || s.reply.is_some());
            Ok(())
        })
        .await
    }

    /// Insert or replace a scene. `previous` is its old name when it is
    /// being renamed.
    pub async fn upsert_scene(
        &self,
        known: &[String],
        previous: Option<&str>,
        scene: Scene,
    ) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            let key = previous.unwrap_or(&scene.name);
            match catalog.scenes.iter_mut().find(|s| s.name == key) {
                Some(existing) => *existing = scene,
                None if previous.is_some() => return Err(CatalogError::NotFound(key.to_string())),
                None => catalog.scenes.push(scene),
            }
            Ok(())
        })
        .await
    }

    /// Insert or replace a room. `previous` is its old name when it is
    /// being renamed; its devices follow the new name. `members`, when
    /// given, is the full list of devices that belong to it afterwards
    /// (devices dropped from the list leave the room).
    pub async fn upsert_room(
        &self,
        known: &[String],
        previous: Option<&str>,
        room: Room,
        members: Option<Vec<String>>,
    ) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            let key = normalize(previous.unwrap_or(&room.name));
            match catalog.rooms.iter_mut().find(|r| normalize(&r.name) == key) {
                Some(existing) => *existing = room.clone(),
                None if previous.is_some() => return Err(CatalogError::NotFound(key)),
                None => catalog.rooms.push(room.clone()),
            }
            for device in &mut catalog.devices {
                if device.room.as_deref().is_some_and(|r| normalize(r) == key) {
                    device.room = Some(room.name.clone());
                }
            }
            if let Some(members) = members {
                for device in &mut catalog.devices {
                    let inside = device.room.as_deref() == Some(room.name.as_str());
                    if inside && !members.contains(&device.name) {
                        device.room = None;
                    }
                }
                for name in members {
                    match catalog.devices.iter_mut().find(|d| d.name == name) {
                        Some(device) => device.room = Some(room.name.clone()),
                        None => catalog.devices.push(DeviceEntry {
                            name,
                            room: Some(room.name.clone()),
                            ..DeviceEntry::default()
                        }),
                    }
                }
            }
            Ok(())
        })
        .await
    }

    /// Remove room `name`; its devices stay, without a room.
    pub async fn delete_room(&self, known: &[String], name: &str) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            let key = normalize(name);
            let before = catalog.rooms.len();
            catalog.rooms.retain(|r| normalize(&r.name) != key);
            if catalog.rooms.len() == before {
                return Err(CatalogError::NotFound(name.to_string()));
            }
            for device in &mut catalog.devices {
                if device.room.as_deref().is_some_and(|r| normalize(r) == key) {
                    device.room = None;
                }
            }
            Ok(())
        })
        .await
    }

    /// Remove scene `name`.
    pub async fn delete_scene(
        &self,
        known: &[String],
        name: &str,
    ) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            let before = catalog.scenes.len();
            catalog.scenes.retain(|s| s.name != name);
            if catalog.scenes.len() == before {
                return Err(CatalogError::NotFound(name.to_string()));
            }
            Ok(())
        })
        .await
    }
}

fn read_catalog(path: &Path) -> Result<Option<Catalog>, CatalogError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.len() > MAX_CATALOG_BYTES {
        return Err(invalid(format!(
            "el catálogo pasa de {MAX_CATALOG_BYTES} bytes"
        )));
    }
    let mut catalog: Catalog = serde_json::from_slice(&std::fs::read(path)?)?;
    if catalog.adopt_device_rooms() {
        tracing::info!(
            rooms = catalog.rooms.len(),
            "command catalog: rooms migrated from device entries"
        );
    }
    catalog.validate(None)?;
    Ok(Some(catalog))
}

async fn write_catalog_atomically(path: &Path, catalog: &Catalog) -> Result<(), CatalogError> {
    let mut bytes = serde_json::to_vec_pretty(catalog)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_follow_devices_renamed_by_the_bridge() {
        let entry = |name: &str, uid: Option<&str>| DeviceEntry {
            name: name.into(),
            label: Some(format!("label {name}")),
            uid: uid.map(str::to_string),
            ..DeviceEntry::default()
        };
        let mut catalog = Catalog {
            devices: vec![entry("Outlet_2 (11)", Some("x_toggle_2")), entry("Gone", Some("y")), entry("Kept", None)],
            scenes: vec![Scene {
                name: "noche".into(),
                actions: vec![
                    SceneAction::device("Outlet_2 (11)", false),
                    SceneAction { all: Some(DeviceKind::Light), except: vec!["Outlet_2 (11)".into()], ..SceneAction::default() },
                ],
                device_triggers: vec![DeviceTrigger { device: "Outlet_2 (11)".into(), on: true }],
                ..Scene::default()
            }],
            ..Catalog::default()
        };
        let live = vec![
            ("Outlet_2 (12)".to_string(), Some("x_toggle_2".to_string())),
            ("Kept".to_string(), None),
        ];
        let renames = catalog.follow_renames(&live);
        assert_eq!(renames, [("Outlet_2 (11)".to_string(), "Outlet_2 (12)".to_string())]);
        assert_eq!(catalog.devices[0].name, "Outlet_2 (12)");
        assert_eq!(catalog.devices[0].label.as_deref(), Some("label Outlet_2 (11)"));
        assert_eq!(catalog.devices[1].name, "Gone", "no live device has its id");
        let scene = &catalog.scenes[0];
        assert_eq!(scene.actions[0].device, "Outlet_2 (12)");
        assert_eq!(scene.actions[1].except, ["Outlet_2 (12)"]);
        assert_eq!(scene.device_triggers[0].device, "Outlet_2 (12)");
        assert!(catalog.follow_renames(&live).is_empty(), "nothing left to move");
    }

    #[test]
    fn a_label_is_a_phrase_that_must_be_unique() {
        let device = |name: &str, label: &str| DeviceEntry {
            name: name.into(),
            label: Some(label.into()),
            ..DeviceEntry::default()
        };
        let ok = Catalog { devices: vec![device("Outlet_1 (5)", "Led pasillo")], ..Catalog::default() };
        assert!(ok.validate(None).is_ok());
        let clash = Catalog {
            devices: vec![device("Outlet_1 (5)", "Led pasillo"), device("Outlet_2 (6)", "led pasillo")],
            ..Catalog::default()
        };
        assert!(clash.validate(None).is_err());
    }

    fn device(name: &str, aliases: &[&str], room: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            room: room.map(str::to_string),
            ..DeviceEntry::default()
        }
    }

    fn room(name: &str, aliases: &[&str]) -> Room {
        Room {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        }
    }

    fn known(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn catalog(rooms: Vec<Room>, devices: Vec<DeviceEntry>) -> Catalog {
        Catalog {
            rooms,
            devices,
            scenes: vec![],
        }
    }

    #[test]
    fn a_routine_can_set_the_volume() {
        let with = |action: SceneAction| Catalog {
            scenes: vec![Scene {
                name: "volumen bajo".into(),
                actions: vec![action],
                ..Scene::default()
            }],
            ..catalog(vec![], vec![device("lampara", &[], None)])
        };
        // No device, and not checked against the known devices.
        assert!(
            with(SceneAction::volume(20))
                .validate(Some(&known(&["lampara"])))
                .is_ok()
        );
        assert!(with(SceneAction::volume(101)).validate(None).is_err());
        let with_device = SceneAction {
            device: "lampara".into(),
            ..SceneAction::volume(20)
        };
        assert!(with(with_device).validate(None).is_err());
        // Saved as `{"volume": 20}`; old files without it still load.
        let json = serde_json::to_string(&SceneAction::volume(20)).unwrap_or_default();
        assert_eq!(json, r#"{"on":false,"volume":20}"#);
        let old: SceneAction =
            serde_json::from_str(r#"{"device":"lampara","on":true}"#).unwrap_or_default();
        assert_eq!(old.volume, None);
        assert!(old.on);
    }

    #[test]
    fn shared_rooms_are_fine_but_aliases_must_be_unique() {
        let ok = catalog(
            vec![room("pasillo", &["recibidor"])],
            vec![
                device("luz pasillo", &["entrada"], Some("pasillo")),
                device("lampara", &[], Some("Pasillo")),
            ],
        );
        // "luz pasillo" and the room "pasillo" are different phrases.
        assert!(ok.validate(None).is_ok());
        assert_eq!(ok.devices_in("pasillo"), ["luz pasillo", "lampara"]);

        let clash = catalog(
            vec![],
            vec![
                device("luz pasillo", &["lámpara"], None),
                device("lampara", &[], None),
            ],
        );
        let error = clash
            .validate(None)
            .expect_err("alias collides after normalization");
        assert!(error.to_string().contains("ya se usa"), "{error}");

        let room_alias_clash = catalog(
            vec![room("pasillo", &["entrada"])],
            vec![device("luz", &["entrada"], None)],
        );
        assert!(room_alias_clash.validate(None).is_err());
    }

    #[test]
    fn devices_must_point_to_an_existing_room() {
        let orphan = catalog(vec![], vec![device("luz techo", &[], Some("cocina"))]);
        assert!(orphan.validate(None).is_err());
        let named_like_a_room =
            catalog(vec![room("Cocina", &[])], vec![device("cocina", &[], None)]);
        assert!(named_like_a_room.validate(None).is_err());
    }

    #[test]
    fn old_catalogues_get_their_rooms_adopted() {
        let mut old: Catalog =
            serde_json::from_str(r#"{"devices":[{"name":"luz pasillo","aliases":["entrada"],"room":"pasillo"},{"name":"tira","room":"Pasillo"}],"scenes":[]}"#)
                .expect("old format parses");
        assert!(old.adopt_device_rooms());
        assert_eq!(old.rooms, [room("pasillo", &[])]);
        assert_eq!(old.devices[1].room.as_deref(), Some("pasillo"));
        assert!(old.validate(None).is_ok());
        assert!(!old.adopt_device_rooms());
        // Kind and backend are left out of the JSON while unset.
        let json = serde_json::to_string(&old.devices[0]).expect("serializes");
        assert!(
            !json.contains("kind") && !json.contains("backend"),
            "{json}"
        );
    }

    #[test]
    fn reserved_and_empty_phrases_are_rejected() {
        let reserved = catalog(vec![], vec![device("luz", &["todas las luces"], None)]);
        assert!(reserved.validate(None).is_err());
        let empty = catalog(vec![], vec![device("luz", &["¿?"], None)]);
        assert!(empty.validate(None).is_err());
    }

    #[test]
    fn scenes_need_actions_on_known_devices_or_a_reply() {
        let scene = |device: &str| Scene {
            name: "modo noche".into(),
            aliases: vec!["noche".into()],
            actions: vec![SceneAction::device(device, false)],
            ..Scene::default()
        };
        let with = |scene: Scene| Catalog {
            scenes: vec![scene],
            ..Catalog::default()
        };
        assert!(
            with(scene("luz pasillo"))
                .validate(Some(&known(&["luz pasillo"])))
                .is_ok()
        );
        assert!(
            with(scene("luz pasillo"))
                .validate(Some(&known(&["otra"])))
                .is_err()
        );
        let empty = Scene {
            name: "vacía".into(),
            ..Scene::default()
        };
        assert!(with(empty.clone()).validate(None).is_err());
        let answer = Scene {
            reply: Some("¡Soy BMO!".into()),
            phrases: vec!["quién eres".into()],
            ..empty
        };
        assert!(with(answer).validate(None).is_ok());
    }

    #[test]
    fn trigger_phrases_must_parse_and_be_unique() {
        let routine = |name: &str, phrases: &[&str]| Scene {
            name: name.into(),
            phrases: phrases.iter().map(|p| p.to_string()).collect(),
            reply: Some("Vale.".into()),
            ..Scene::default()
        };
        let two = Catalog {
            scenes: vec![
                routine("dormir", &["(me voy a dormir|buenas noches) [bmo]"]),
                routine("salir", &["me voy"]),
            ],
            ..Catalog::default()
        };
        assert!(two.validate(None).is_ok());
        let phrases: Vec<String> = two.trigger_phrases().into_iter().map(|(p, _)| p).collect();
        assert_eq!(
            phrases,
            [
                "me voy a dormir",
                "me voy a dormir",
                "buenas noches",
                "buenas noches",
                "me voy"
            ]
        );

        let clash = Catalog {
            scenes: vec![
                routine("dormir", &["buenas noches"]),
                routine("otra", &["oye bmo, buenas noches"]),
            ],
            ..Catalog::default()
        };
        let error = clash
            .validate(None)
            .expect_err("same phrase after stripping wrappers");
        assert!(error.to_string().contains("ya dispara"), "{error}");
        let broken = Catalog {
            scenes: vec![routine("x", &["(a|b"])],
            ..Catalog::default()
        };
        assert!(broken.validate(None).is_err());
        let courtesy = Catalog {
            scenes: vec![routine("x", &["por favor"])],
            ..Catalog::default()
        };
        assert!(courtesy.validate(None).is_err());
    }

    #[tokio::test]
    async fn store_persists_and_rejects_bad_changes_without_touching_disk() {
        let dir = std::env::temp_dir().join(format!("bmo-catalog-test-{}", std::process::id()));
        let path = dir.join("comandos.json");
        let store = CatalogStore::load(&path);
        let names = known(&["luz pasillo"]);
        assert!(
            store
                .upsert_device(&names, device("luz pasillo", &[], Some("pasillo")))
                .await
                .is_err()
        );
        store
            .upsert_room(&names, None, room("pasillo", &[]), None)
            .await
            .expect("room");
        store
            .upsert_device(&names, device("luz pasillo", &["entrada"], Some("pasillo")))
            .await
            .expect("valid entry");
        let reloaded = CatalogStore::load(&path).current();
        assert_eq!(reloaded.devices.len(), 1);

        let bad = store
            .upsert_device(&names, device("otra", &["entrada"], None))
            .await;
        assert!(bad.is_err());
        assert_eq!(CatalogStore::load(&path).current(), reloaded);

        assert!(matches!(
            store.delete_scene(&names, "nada").await,
            Err(CatalogError::NotFound(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rooms_rename_move_members_and_delete() {
        let dir = std::env::temp_dir().join(format!("bmo-catalog-rooms-{}", std::process::id()));
        let path = dir.join("comandos.json");
        let store = CatalogStore::load(&path);
        let live = known(&["luz techo", "enchufe monitor"]);
        store
            .upsert_room(
                &live,
                None,
                room("estudio", &[]),
                Some(known(&["luz techo"])),
            )
            .await
            .expect("new room with a member");
        let renamed = store
            .upsert_room(
                &live,
                Some("Estudio"),
                room("despacho", &["estudio"]),
                Some(known(&["enchufe monitor"])),
            )
            .await
            .expect("rename and change members");
        assert_eq!(renamed.rooms, [room("despacho", &["estudio"])]);
        assert_eq!(renamed.devices_in("despacho"), ["enchufe monitor"]);
        assert_eq!(
            renamed.device("luz techo").and_then(|d| d.room.clone()),
            None
        );

        let wifi = DeviceEntry {
            backend: Backend::Wifi,
            kind: Some(DeviceKind::Plug),
            ..device("ventilador", &[], Some("despacho"))
        };
        store.upsert_device(&live, wifi).await.expect("wifi device");
        store
            .upsert_scene(
                &live,
                None,
                Scene {
                    name: "calor".into(),
                    actions: vec![SceneAction::device("ventilador", true)],
                    ..Scene::default()
                },
            )
            .await
            .expect("scene on a catalogue-only device");
        let after = store
            .delete_device(&live, "ventilador")
            .await
            .expect("delete wifi device");
        assert!(after.scenes.is_empty(), "a routine left empty is removed");

        let after = store
            .delete_room(&live, "despacho")
            .await
            .expect("delete room");
        assert!(after.rooms.is_empty());
        assert!(after.devices.iter().all(|d| d.room.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn routine_triggers_are_validated_and_disabled_ones_stay_quiet() {
        let on = |device: &str| SceneAction::device(device, true);
        let mut scene = Scene {
            name: "despertar".into(),
            phrases: vec!["buenos dias".into()],
            actions: vec![on("lampara")],
            schedules: vec![Schedule {
                at: "07:30".into(),
                days: vec![1, 5],
            }],
            device_triggers: vec![DeviceTrigger {
                device: "puerta".into(),
                on: true,
            }],
            ..Scene::default()
        };
        let with = |scene: &Scene| Catalog {
            scenes: vec![scene.clone()],
            ..Catalog::default()
        };
        assert!(
            with(&scene)
                .validate(Some(&known(&["lampara", "puerta"])))
                .is_ok()
        );
        // Trigger devices must exist too.
        assert!(with(&scene).validate(Some(&known(&["lampara"]))).is_err());
        assert_eq!(with(&scene).trigger_phrases().len(), 1);

        scene.schedules[0].at = "25:00".into();
        assert!(with(&scene).validate(None).is_err());
        scene.schedules[0] = Schedule {
            at: "07:30".into(),
            days: vec![8],
        };
        assert!(with(&scene).validate(None).is_err());

        // Off: its phrases no longer trigger it; "enabled" is only stored
        // when false, so old files stay the same.
        scene.schedules.clear();
        scene.enabled = false;
        assert!(with(&scene).trigger_phrases().is_empty());
        let json = serde_json::to_value(&scene).expect("json");
        assert_eq!(json["enabled"], false);
        let back: Scene = serde_json::from_str(r#"{"name":"x","actions":[]}"#).expect("old scene");
        assert!(back.enabled);
        assert_eq!(back.speak_on, SpeakOn::Source);
        assert!(json.get("speak_on").is_none(), "the default is not stored");
    }

    #[test]
    fn only_all_actions_leave_devices_out_and_pi_is_stored() {
        let with = |action: SceneAction| Catalog {
            scenes: vec![Scene {
                name: "salir".into(),
                actions: vec![action],
                ..Scene::default()
            }],
            ..Catalog::default()
        };
        let all_but = SceneAction {
            all: Some(DeviceKind::Light),
            except: vec!["lampara".into()],
            on: false,
            ..SceneAction::default()
        };
        assert!(with(all_but).validate(Some(&known(&["lampara"]))).is_ok());
        let one_but = SceneAction {
            except: vec!["lampara".into()],
            ..SceneAction::device("tele", false)
        };
        assert!(
            with(one_but)
                .validate(Some(&known(&["lampara", "tele"])))
                .is_err()
        );

        let scene = Scene {
            name: "x".into(),
            speak_on: SpeakOn::Pi,
            ..Scene::default()
        };
        assert_eq!(
            serde_json::to_value(&scene).expect("json")["speak_on"],
            "pi"
        );
    }
}
