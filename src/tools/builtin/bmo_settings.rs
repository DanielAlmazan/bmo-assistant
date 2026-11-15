//! BMO's own runtime settings by voice or chat: "desactiva las alertas de
//! gatos", "pausa la detección", "avisa como mucho cada 10 minutos",
//! "¿están activadas las alertas?".
//!
//! It changes the same [`SettingsStore`] as `/ajustes` (web and Telegram),
//! so changes apply at once and persist.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::settings::{SettingsPatch, SettingsStore};
use crate::tools::commands::{Clause, ClauseMatch, ResolveContext, Verb};
use crate::tools::{Tool, ToolError};

/// Arguments of `bmo_settings`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsArgs {
    /// New value for cat detection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cat_detection: Option<bool>,
    /// New value for Telegram cat alerts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cat_alerts: Option<bool>,
    /// New minimum minutes between alerts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert_cooldown_minutes: Option<u32>,
    /// Only report the current values.
    #[serde(default)]
    pub query: bool,
}

/// Reads and changes cat detection and alert settings.
pub struct BmoSettings {
    settings: Arc<SettingsStore>,
}

impl BmoSettings {
    /// Tool backed by `settings`.
    pub fn new(settings: Arc<SettingsStore>) -> Self {
        Self { settings }
    }
}

const DETECTION: &[&str] = &[
    "deteccion",
    "detector",
    "detectar",
    "vigilancia",
    "vigilar",
    "vigila",
];
const ALERTS: &[&str] = &[
    "alertas",
    "alerta",
    "avisos",
    "aviso",
    "avisar",
    "avisame",
    "avises",
    "avisa",
    "notificaciones",
    "notificacion",
];
/// Verbs only meaningful for settings (too ambiguous for the generic list).
const EXTRA_OFF: &[&str] = &[
    "pausa",
    "pausar",
    "para",
    "parar",
    "silencia",
    "silenciar",
    "quita",
    "deja",
];
const EXTRA_ON: &[&str] = &["reanuda", "reanudar", "vuelve", "pon"];
const QUERY: &[&str] = &["estan", "esta", "como", "estado", "tengo", "tienes"];

/// Spanish words for the cooldown values people say most.
const NUMBER_WORDS: &[(&str, u32)] = &[
    ("un", 1),
    ("uno", 1),
    ("dos", 2),
    ("tres", 3),
    ("cinco", 5),
    ("diez", 10),
    ("quince", 15),
    ("veinte", 20),
    ("treinta", 30),
    ("cuarenta", 40),
    ("sesenta", 60),
    ("media", 30),
    ("noventa", 90),
];

/// Minutes in "cada 10 minutos" / "cada media hora" / "cada hora".
fn cooldown_minutes(clause: &Clause) -> Option<u32> {
    let words: Vec<&str> = clause.words().collect();
    let cada = words.iter().position(|w| *w == "cada")?;
    let rest = &words[cada + 1..];
    let (value, unit) = match rest {
        ["hora", ..] => return Some(60),
        ["media", "hora", ..] => return Some(30),
        [n, unit, ..] => (*n, *unit),
        _ => return None,
    };
    let n = value.parse::<u32>().ok().or_else(|| {
        NUMBER_WORDS
            .iter()
            .find(|(w, _)| *w == value)
            .map(|(_, n)| *n)
    })?;
    match unit {
        "minuto" | "minutos" | "min" => Some(n),
        "hora" | "horas" => n.checked_mul(60),
        _ => None,
    }
}

#[async_trait::async_trait]
impl Tool for BmoSettings {
    fn name(&self) -> &'static str {
        "bmo_settings"
    }

    fn description(&self) -> &'static str {
        "Activa o desactiva la detección y las alertas de gatos, y cambia el intervalo entre avisos."
    }

    fn parameter_schema(&self) -> &'static str {
        r#"{"cat_detection":false,"cat_alerts":true,"alert_cooldown_minutes":10,"query":false}"#
    }

    fn intent_only(&self) -> bool {
        true
    }

    fn match_clause(&self, clause: &Clause, _ctx: &ResolveContext) -> ClauseMatch {
        let detection = clause.words().any(|w| DETECTION.contains(&w));
        let alerts = clause.words().any(|w| ALERTS.contains(&w));
        if !detection && !alerts {
            return ClauseMatch::NoMatch;
        }
        let mut args = SettingsArgs::default();
        if alerts {
            if let Some(minutes) = cooldown_minutes(clause) {
                args.alert_cooldown_minutes = Some(minutes);
            }
        }
        let verb = clause.verb.or_else(|| {
            if clause.words().any(|w| EXTRA_OFF.contains(&w)) || clause.has("no me avises") {
                Some(Verb::Off)
            } else if clause.words().any(|w| EXTRA_ON.contains(&w)) {
                Some(Verb::On)
            } else {
                None
            }
        });
        if args.alert_cooldown_minutes.is_none() {
            match verb {
                Some(verb) => {
                    let on = verb == Verb::On;
                    if detection {
                        args.cat_detection = Some(on);
                    }
                    if alerts {
                        args.cat_alerts = Some(on);
                    }
                }
                None if clause.words().any(|w| QUERY.contains(&w)) => args.query = true,
                None => return ClauseMatch::NoMatch,
            }
        }
        match serde_json::to_string(&args) {
            Ok(json) => ClauseMatch::Call(json),
            Err(error) => {
                tracing::warn!(%error, "bmo_settings: could not encode arguments");
                ClauseMatch::NoMatch
            }
        }
    }

    async fn execute(&self, args: &str) -> Result<String, ToolError> {
        let fail = |source: anyhow::Error| ToolError {
            name: self.name().into(),
            source,
        };
        let args: SettingsArgs = serde_json::from_str(args).map_err(|e| fail(e.into()))?;
        if args.query {
            let now = self.settings.current();
            let state = |on: bool| if on { "activada" } else { "desactivada" };
            let alerts = if now.cat_alerts {
                "activados"
            } else {
                "desactivados"
            };
            let cooldown = match now.alert_cooldown_minutes {
                0 => String::new(),
                n => format!(", como mucho uno cada {n} minutos"),
            };
            return Ok(format!(
                "La detección de gatos está {} y los avisos por Telegram están {alerts}{cooldown}.",
                state(now.cat_detection)
            ));
        }
        let patch = SettingsPatch {
            cat_detection: args.cat_detection,
            cat_alerts: args.cat_alerts,
            alert_cooldown_minutes: args.alert_cooldown_minutes,
            ..SettingsPatch::default()
        };
        match self.settings.update(&patch).await {
            Ok(_) => Ok(settings_reply(&args)),
            // Out-of-range values are the user's to fix: say why.
            Err(crate::settings::SettingsError::Invalid(reason)) => {
                Ok(format!("No puedo: {reason}."))
            }
            Err(error) => Err(fail(error.into())),
        }
    }

    fn user_facing_summary(&self, _user_message: &str, result: &str) -> Option<String> {
        Some(result.to_string())
    }
}

/// Confirmation for an accepted change. Pure, for tests.
pub fn settings_reply(args: &SettingsArgs) -> String {
    let mut parts = Vec::new();
    if let Some(on) = args.cat_detection {
        parts.push(
            if on {
                "He activado la detección de gatos."
            } else {
                "He pausado la detección de gatos."
            }
            .to_string(),
        );
    }
    if let Some(on) = args.cat_alerts {
        parts.push(
            if on {
                "He activado los avisos de gatos."
            } else {
                "He desactivado los avisos de gatos."
            }
            .to_string(),
        );
    }
    if let Some(minutes) = args.alert_cooldown_minutes {
        parts.push(match minutes {
            0 => "Ahora aviso cada vez que entra un gato.".to_string(),
            1 => "Ahora aviso como mucho una vez por minuto.".to_string(),
            n => format!("Ahora aviso como mucho una vez cada {n} minutos."),
        });
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::commands::split_clauses;

    fn store() -> (Arc<SettingsStore>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "bmo-settings-tool-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        (Arc::new(SettingsStore::load(&path)), path)
    }

    fn matched(text: &str) -> ClauseMatch {
        let (settings, _) = store();
        BmoSettings::new(settings)
            .match_clause(&split_clauses(text).remove(0), &ResolveContext::default())
    }

    fn call(args: SettingsArgs) -> ClauseMatch {
        ClauseMatch::Call(serde_json::to_string(&args).expect("json"))
    }

    #[test]
    fn understands_toggles_cooldowns_and_questions() {
        assert_eq!(
            matched("Desactiva las alertas de gatos"),
            call(SettingsArgs {
                cat_alerts: Some(false),
                ..Default::default()
            })
        );
        assert_eq!(
            matched("pausa la detección"),
            call(SettingsArgs {
                cat_detection: Some(false),
                ..Default::default()
            })
        );
        assert_eq!(
            matched("reanuda la vigilancia"),
            call(SettingsArgs {
                cat_detection: Some(true),
                ..Default::default()
            })
        );
        assert_eq!(
            matched("no me avises de los gatos"),
            call(SettingsArgs {
                cat_alerts: Some(false),
                ..Default::default()
            })
        );
        assert_eq!(
            matched("avísame como mucho cada diez minutos"),
            call(SettingsArgs {
                alert_cooldown_minutes: Some(10),
                ..Default::default()
            })
        );
        assert_eq!(
            matched("avisos cada media hora"),
            call(SettingsArgs {
                alert_cooldown_minutes: Some(30),
                ..Default::default()
            })
        );
        assert_eq!(
            matched("¿están activadas las alertas?"),
            call(SettingsArgs {
                query: true,
                ..Default::default()
            })
        );
        assert_eq!(matched("apaga la luz del pasillo"), ClauseMatch::NoMatch);
        assert_eq!(matched("las alertas"), ClauseMatch::NoMatch);
    }

    #[tokio::test]
    async fn execute_changes_the_shared_store() {
        let (settings, path) = store();
        let tool = BmoSettings::new(settings.clone());
        let reply = tool.execute(r#"{"cat_alerts":false}"#).await.expect("ok");
        assert_eq!(reply, "He desactivado los avisos de gatos.");
        assert!(!settings.current().cat_alerts);
        let reply = tool.execute(r#"{"query":true}"#).await.expect("ok");
        assert!(reply.contains("desactivados"), "{reply}");
        let reply = tool
            .execute(r#"{"alert_cooldown_minutes":100000}"#)
            .await
            .expect("ok");
        assert!(reply.starts_with("No puedo"), "{reply}");
        if let Err(error) = std::fs::remove_file(&path) {
            eprintln!("cleanup: {error}");
        }
    }
}
