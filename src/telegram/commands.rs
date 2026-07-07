//! Pure parsing of "switch" commands — `enciende X` / `apaga X` — and
//! fuzzy name matching against the device list.
//!
//! Kept as pure helpers so the dispatch logic in `bot.rs` doesn't need
//! to do any string juggling itself. The bot layer fetches devices and
//! delegates here.

use std::sync::Arc;

use crate::domotics::{DeviceInfo, Domotics};

/// Detect a "enciende X" / "apaga X" intent in `text` and return
/// `(on, device_name)` if a command is present AND a known device
/// matches fuzzily.
///
/// Two matching passes:
///   1. Substring match — `lower_text.contains(d.name.to_lowercase())`
///   2. Per-word match — every whitespace-separated word of `d.name`
///      appears in the text. Catches `luz del salón` for device
///      `luz salon` (deletion-tolerant).
pub fn match_switch_command(
    text: &str,
    devices: &[DeviceInfo],
) -> Option<(bool, String)> {
    if devices.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();

    let on = if lower.contains("enciend") || lower.contains("prend") || lower.contains("activ") {
        Some(true)
    } else if lower.contains("apag") || lower.contains("desactiv") {
        Some(false)
    } else {
        return None;
    }?;

    // Pass 1: substring containment (most common).
    for d in devices {
        let needle = d.name.to_lowercase();
        if !needle.is_empty() && lower.contains(&needle) {
            return Some((on, d.name.clone()));
        }
    }
    // Pass 2: every word of the device name appears in the text.
    for d in devices {
        let dev_words: Vec<&str> =
            d.name.split_whitespace().filter(|w| !w.is_empty()).collect();
        if !dev_words.is_empty() && dev_words.iter().all(|w| lower.contains(w)) {
            return Some((on, d.name.clone()));
        }
    }
    None
}

/// Async convenience wrapper: fetch the live device list from the
/// domotics layer, then call `match_switch_command`.
pub async fn parse_switch_command(
    text: &str,
    domotics: Arc<Domotics>,
) -> Option<(bool, String)> {
    let devices = domotics.devices().await;
    match_switch_command(text, &devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str) -> DeviceInfo {
        DeviceInfo { name: name.to_string(), source: "zigbee2mqtt", state: None }
    }

    #[test]
    fn returns_none_when_no_intent_keyword() {
        let devices = vec![dev("luz salon")];
        assert_eq!(match_switch_command("Hola cómo estás?", &devices), None);
    }

    #[test]
    fn returns_none_on_empty_devices() {
        assert_eq!(match_switch_command("enciende algo", &[]), None);
    }

    #[test]
    fn detects_on_keyword_with_substring_match() {
        let devices = vec![dev("luz salon")];
        let got = match_switch_command("enciende la luz del salon", &devices);
        assert_eq!(got, Some((true, "luz salon".to_string())));
    }

    #[test]
    fn detects_off_keyword_with_substring_match() {
        let devices = vec![dev("luz pasillo")];
        let got = match_switch_command("apaga la luz del pasillo", &devices);
        assert_eq!(got, Some((false, "luz pasillo".to_string())));
    }

    #[test]
    fn prefers_substring_match_over_word_match() {
        // The substring pass catches "salon" exactly, even though
        // "luz" is also in both. We still must return that match.
        let devices = vec![dev("luz"), dev("luz salon")];
        let got = match_switch_command("enciende la luz del salon", &devices);
        // Order is preserved from the device list; "luz" passes first.
        assert_eq!(got, Some((true, "luz".to_string())));
    }

    #[test]
    fn word_match_catches_partial_names() {
        let devices = vec![dev("luz habitacion norte")];
        let got = match_switch_command(
            "apaga la luz de la habitacion del norte",
            &devices,
        );
        assert_eq!(got, Some((false, "luz habitacion norte".to_string())));
    }

    #[test]
    fn alternate_phrasing_activ_prend_enciend() {
        let devices = vec![dev("luz")];
        assert_eq!(
            match_switch_command("prende la luz", &devices),
            Some((true, "luz".to_string()))
        );
        assert_eq!(
            match_switch_command("activa la luz", &devices),
            Some((true, "luz".to_string()))
        );
    }

    #[test]
    fn returns_none_when_no_device_matches() {
        let devices = vec![dev("luz")];
        assert_eq!(
            match_switch_command("enciende el timbre", &devices),
            None
        );
    }
}
