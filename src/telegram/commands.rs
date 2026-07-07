//! Pure parsing of "switch" commands — `enciende X` / `apaga X` — and
//! fuzzy name matching against the device list.
//!
//! Kept as pure helpers so the dispatch logic in `bot.rs` doesn't need
//! to do any string juggling itself. The bot layer fetches devices and
//! delegates here.

use std::sync::Arc;

use crate::domotics::{DeviceInfo, Domotics};

/// Normalize a string for accent/case-insensitive comparison.
///
/// Replaces Spanish accented vowels and `ñ` with ASCII digraphs
/// (`ñ → ny`) and lowercases the result. The bot speaks Spanish, so
/// handling the full Spanish set is sufficient. Zigbee2MQTT typically
/// exposes device names ASCII-only, so without this a phrase like
/// "enciende el salón" would not match a device named "salon".
///
/// `ñ → ny` preserves the palatal distinction (a convention used in
/// Argentina and historically across Romance-language typography). The
/// tradeoff vs. `ñ → n` is that a device registered ASCII as `bano`
/// would not match `baño` if the bot ever sees one — there's exactly
/// that case as a `#[test]` below so we notice if it bites us.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let next = match c {
            'á' | 'Á' => "a",
            'é' | 'É' => "e",
            'í' | 'Í' => "i",
            'ó' | 'Ó' => "o",
            'ú' | 'Ú' => "u",
            'ü' | 'Ü' => "u",
            'ñ' | 'Ñ' => "ny",
            _ => {
                out.push(c);
                continue;
            }
        };
        out.push_str(next);
    }
    out.to_lowercase()
}

/// Detect a "enciende X" / "apaga X" intent in `text` and return
/// `(on, device_name)` if a command is present AND a known device
/// matches fuzzily.
///
/// Both sides are normalized (Spanish diacritics stripped, `ñ → ny`,
/// case lowered) before matching, so the user can type "enciende el
/// salón" and still hit a device registered as "salon" (zigbee2mqtt
/// exposes ASCII-only names by default).
///
/// Two matching passes:
///   1. Substring match — `lower_text.contains(d.name_normalized)`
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
    let lower = normalize(text);

    let on = if lower.contains("enciend") || lower.contains("prend") || lower.contains("activ") {
        Some(true)
    } else if lower.contains("apag") || lower.contains("desactiv") {
        Some(false)
    } else {
        return None;
    }?;

    for d in devices {
        let needle = normalize(&d.name);

        // Pass 1: substring containment (most common).
        if !needle.is_empty() && lower.contains(&needle) {
            return Some((on, d.name.clone()));
        }
        // Pass 2: every word of the device name appears in the text.
        // Borrow lives inside the loop body — `needle` stays alive
        // until `words` is consumed below.
        let words: Vec<&str> = needle
            .split_whitespace()
            .filter(|w| !w.is_empty())
            .collect();
        if !words.is_empty() && words.iter().all(|w| lower.contains(w)) {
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
        DeviceInfo {
            name: name.to_string(),
            source: "zigbee2mqtt",
            state: None,
        }
    }

    // ── normalize ────────────────────────────────────────────────────────

    #[test]
    fn normalize_strips_vowel_tildes_and_lowercases() {
        assert_eq!(normalize("Salón"), "salon");
        assert_eq!(normalize("HABITACIÓN"), "habitacion");
        assert_eq!(normalize("Lüz"), "luz");
        assert_eq!(normalize("sofá"), "sofa");
    }

    #[test]
    fn normalize_maps_ñ_to_ny_digraph() {
        assert_eq!(normalize("baño"), "banyo");
        assert_eq!(normalize("PIÑA"), "pinya");
        assert_eq!(normalize("señal"), "senyal");
    }

    #[test]
    fn normalize_leaves_ascii_untouched() {
        assert_eq!(normalize("hola luz salon"), "hola luz salon");
        assert_eq!(normalize(""), "");
        assert_eq!(normalize("LIGHTS"), "lights");
    }

    // ── match_switch_command, plain ASCII (regression tests) ─────────────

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
        let got =
            match_switch_command("apaga la luz de la habitacion del norte", &devices);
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
        assert_eq!(match_switch_command("enciende el timbre", &devices), None);
    }

    // ── match_switch_command, accent-aware (the new behavior) ────────────

    #[test]
    fn tilde_in_input_matches_ascii_device() {
        // Real-world case: zigbee2mqtt exposes ASCII names, user types
        // with tildes. Was the original failing case from TODO.md.
        let devices = vec![dev("luz salon")];
        let got = match_switch_command("enciende la luz del salón", &devices);
        assert_eq!(got, Some((true, "luz salon".to_string())));
    }

    #[test]
    fn tilde_in_device_name_matches_plain_input() {
        // Defensive: if a device happens to be registered with a tilde,
        // we still match plain input.
        let devices = vec![dev("luz habitación")];
        let got =
            match_switch_command("enciende la luz de la habitacion", &devices);
        assert_eq!(got, Some((true, "luz habitación".to_string())));
    }

    #[test]
    fn ny_digraph_matches_input_with_enye() {
        // ñ → ny on both sides — pino/a, baño, etc. match cleanly.
        let devices = vec![dev("baño")];
        let got = match_switch_command("enciende el baño", &devices);
        assert_eq!(got, Some((true, "baño".to_string())));
    }

    #[test]
    fn tilde_normalization_does_not_create_false_positives() {
        // Adding normalization mustn't accidentally match unrelated
        // devices where the user's text has an accent that, stripped,
        // happens to look like the device name.
        let devices = vec![dev("salon")];
        assert_eq!(match_switch_command("enciende el timbre", &devices), None);
    }

    #[test]
    fn documented_quirk_ascii_device_with_enye_does_not_match_enye_input() {
        // Documents the `ñ → ny` tradeoff: a device registered as ASCII
        // `bano` will not match an input with `baño`. If this ever
        // bites us in production, change `normalize` to map `ñ → n`
        // and this test will tell us if anything else broke.
        let devices = vec![dev("bano")];
        assert_eq!(
            match_switch_command("enciende el baño", &devices),
            None
        );
    }
}
