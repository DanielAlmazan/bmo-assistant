//! User-editable catalogue of device aliases, rooms and scenes.
//!
//! The catalogue is what lets "enciende el salón" mean two Zigbee lights:
//! devices keep their Zigbee2MQTT friendly name and gain spoken aliases and
//! an optional room; scenes are named lists of on/off actions. It is
//! persisted as JSON (`data/comandos.json`, edited from the web page
//! `/comandos`) and validated so that every spoken phrase points to exactly
//! one thing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Mutex, watch};

use crate::tools::intents::normalize;

/// Default location of the catalogue file.
pub const DEFAULT_CATALOG_PATH: &str = "data/comandos.json";
const MAX_CATALOG_BYTES: u64 = 256 * 1024;
const MAX_NAME_CHARS: usize = 60;
const MAX_ALIASES: usize = 20;
const MAX_SCENES: usize = 100;
const MAX_DEVICES: usize = 200;
const MAX_SCENE_ACTIONS: usize = 50;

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

/// Extra names and the room of one Zigbee device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceEntry {
    /// Zigbee2MQTT friendly name (what MQTT topics use).
    pub name: String,
    /// Other ways to call it ("lámpara", "luz de la entrada").
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Room it belongs to ("salón"); devices sharing a room are switched
    /// together by "enciende el salón".
    #[serde(default)]
    pub room: Option<String>,
}

/// One step of a scene.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneAction {
    /// Zigbee2MQTT friendly name of the device.
    pub device: String,
    /// Whether the scene turns it on (`true`) or off.
    pub on: bool,
}

/// A named group of actions run together ("modo noche").
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    /// Scene name as spoken.
    pub name: String,
    /// Other names for it.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Actions, run in order.
    #[serde(default)]
    pub actions: Vec<SceneAction>,
}

/// The whole catalogue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Per-device aliases and rooms.
    #[serde(default)]
    pub devices: Vec<DeviceEntry>,
    /// Scenes.
    #[serde(default)]
    pub scenes: Vec<Scene>,
}

impl Catalog {
    /// Entry for the Zigbee device `name`, if it has one.
    pub fn device(&self, name: &str) -> Option<&DeviceEntry> {
        self.devices.iter().find(|d| d.name == name)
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
            return Err(invalid(format!("como mucho {MAX_SCENES} escenas")));
        }

        // Every spoken phrase → what it names. Rooms may be shared by
        // several devices, so they are recorded once per room.
        let mut phrases: HashMap<String, String> = HashMap::new();
        let mut claim = |phrase: &str, owner: String| -> Result<(), CatalogError> {
            let key = check_phrase(phrase)?;
            if RESERVED_PHRASES.contains(&key.as_str()) {
                return Err(invalid(format!("«{phrase}» está reservado para «todos los dispositivos»")));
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

        let mut seen_devices = std::collections::HashSet::new();
        for device in &self.devices {
            if !seen_devices.insert(device.name.as_str()) {
                return Err(invalid(format!("el dispositivo «{}» está repetido", device.name)));
            }
            if device.aliases.len() > MAX_ALIASES {
                return Err(invalid(format!("como mucho {MAX_ALIASES} alias por dispositivo")));
            }
            let owner = format!("el dispositivo «{}»", device.name);
            claim(&device.name, owner.clone())?;
            for alias in &device.aliases {
                claim(alias, owner.clone())?;
            }
        }
        for device in &self.devices {
            if let Some(room) = &device.room {
                claim(room, format!("la habitación «{room}»"))?;
            }
        }
        let mut seen_scenes = std::collections::HashSet::new();
        for scene in &self.scenes {
            if !seen_scenes.insert(normalize(&scene.name)) {
                return Err(invalid(format!("la escena «{}» está repetida", scene.name)));
            }
            if scene.aliases.len() > MAX_ALIASES {
                return Err(invalid(format!("como mucho {MAX_ALIASES} alias por escena")));
            }
            if scene.actions.is_empty() {
                return Err(invalid(format!("la escena «{}» no tiene acciones", scene.name)));
            }
            if scene.actions.len() > MAX_SCENE_ACTIONS {
                return Err(invalid(format!("como mucho {MAX_SCENE_ACTIONS} acciones por escena")));
            }
            let owner = format!("la escena «{}»", scene.name);
            claim(&scene.name, owner.clone())?;
            for alias in &scene.aliases {
                claim(alias, owner.clone())?;
            }
            if let Some(known) = known_devices {
                for action in &scene.actions {
                    if !known.iter().any(|name| *name == action.device) {
                        return Err(invalid(format!(
                            "la escena «{}» usa «{}», que no es un dispositivo conocido",
                            scene.name, action.device
                        )));
                    }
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
        return Err(invalid(format!("«{phrase}» es demasiado largo (máximo {MAX_NAME_CHARS} caracteres)")));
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

    /// Snapshot of the current catalogue.
    pub fn current(&self) -> Catalog {
        self.tx.borrow().clone()
    }

    /// Apply `change` to a copy of the catalogue, validate it against
    /// `known_devices`, persist it and publish it. On error nothing
    /// changes.
    pub async fn update(
        &self,
        known_devices: &[String],
        change: impl FnOnce(&mut Catalog) -> Result<(), CatalogError>,
    ) -> Result<Catalog, CatalogError> {
        let _guard = self.update_lock.lock().await;
        let mut next = self.current();
        change(&mut next)?;
        next.validate(Some(known_devices))?;
        write_catalog_atomically(&self.path, &next).await?;
        self.tx.send_replace(next.clone());
        tracing::info!(
            devices = next.devices.len(),
            scenes = next.scenes.len(),
            "command catalog updated"
        );
        Ok(next)
    }

    /// Insert or replace the entry for device `entry.name`.
    pub async fn upsert_device(&self, known: &[String], entry: DeviceEntry) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            match catalog.devices.iter_mut().find(|d| d.name == entry.name) {
                Some(existing) => *existing = entry,
                None => catalog.devices.push(entry),
            }
            Ok(())
        })
        .await
    }

    /// Remove the entry for device `name` (its aliases and room).
    pub async fn delete_device(&self, known: &[String], name: &str) -> Result<Catalog, CatalogError> {
        self.update(known, |catalog| {
            let before = catalog.devices.len();
            catalog.devices.retain(|d| d.name != name);
            if catalog.devices.len() == before {
                return Err(CatalogError::NotFound(name.to_string()));
            }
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

    /// Remove scene `name`.
    pub async fn delete_scene(&self, known: &[String], name: &str) -> Result<Catalog, CatalogError> {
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
        return Err(invalid(format!("el catálogo pasa de {MAX_CATALOG_BYTES} bytes")));
    }
    let catalog: Catalog = serde_json::from_slice(&std::fs::read(path)?)?;
    catalog.validate(None)?;
    Ok(Some(catalog))
}

async fn write_catalog_atomically(path: &Path, catalog: &Catalog) -> Result<(), CatalogError> {
    let mut bytes = serde_json::to_vec_pretty(catalog)?;
    bytes.push(b'\n');
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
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

    fn device(name: &str, aliases: &[&str], room: Option<&str>) -> DeviceEntry {
        DeviceEntry {
            name: name.into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            room: room.map(str::to_string),
        }
    }

    fn known(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn shared_rooms_are_fine_but_aliases_must_be_unique() {
        let ok = Catalog {
            devices: vec![
                device("luz pasillo", &["entrada"], Some("pasillo")),
                device("lampara", &[], Some("pasillo")),
            ],
            scenes: vec![],
        };
        // "luz pasillo" and the room "pasillo" are different phrases.
        assert!(ok.validate(None).is_ok());

        let clash = Catalog {
            devices: vec![device("luz pasillo", &["lámpara"], None), device("lampara", &[], None)],
            scenes: vec![],
        };
        let error = clash.validate(None).expect_err("alias collides after normalization");
        assert!(error.to_string().contains("ya se usa"), "{error}");
    }

    #[test]
    fn room_cannot_reuse_a_device_name() {
        let catalog = Catalog {
            devices: vec![device("cocina", &[], None), device("luz techo", &[], Some("Cocina"))],
            scenes: vec![],
        };
        assert!(catalog.validate(None).is_err());
    }

    #[test]
    fn reserved_and_empty_phrases_are_rejected() {
        let reserved = Catalog { devices: vec![device("luz", &["todas las luces"], None)], scenes: vec![] };
        assert!(reserved.validate(None).is_err());
        let empty = Catalog { devices: vec![device("luz", &["¿?"], None)], scenes: vec![] };
        assert!(empty.validate(None).is_err());
    }

    #[test]
    fn scenes_need_actions_on_known_devices() {
        let scene = |device: &str| Scene {
            name: "modo noche".into(),
            aliases: vec!["noche".into()],
            actions: vec![SceneAction { device: device.into(), on: false }],
        };
        let catalog = Catalog { devices: vec![], scenes: vec![scene("luz pasillo")] };
        assert!(catalog.validate(Some(&known(&["luz pasillo"]))).is_ok());
        assert!(catalog.validate(Some(&known(&["otra"]))).is_err());
        let empty = Catalog { devices: vec![], scenes: vec![Scene { name: "vacía".into(), ..Scene::default() }] };
        assert!(empty.validate(None).is_err());
    }

    #[tokio::test]
    async fn store_persists_and_rejects_bad_changes_without_touching_disk() {
        let dir = std::env::temp_dir().join(format!("bmo-catalog-test-{}", std::process::id()));
        let path = dir.join("comandos.json");
        let store = CatalogStore::load(&path);
        let names = known(&["luz pasillo"]);
        store
            .upsert_device(&names, device("luz pasillo", &["entrada"], Some("pasillo")))
            .await
            .expect("valid entry");
        let reloaded = CatalogStore::load(&path).current();
        assert_eq!(reloaded.devices.len(), 1);

        let bad = store.upsert_device(&names, device("otra", &["entrada"], None)).await;
        assert!(bad.is_err());
        assert_eq!(CatalogStore::load(&path).current(), reloaded);

        assert!(matches!(
            store.delete_scene(&names, "nada").await,
            Err(CatalogError::NotFound(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
