//! Pure parsing of "switch" commands — `enciende X` / `apaga X` — and
//! fuzzy name matching against the device list.
//!
//! Kept as pure helpers so the dispatch logic in `bot.rs` doesn't need
//! to do any string juggling itself. The bot layer fetches devices and
//! delegates here.

use std::sync::Arc;

use crate::domotics::{DeviceInfo, Domotics};

/// Map a single code point to its ASCII fallback. Returns `Some(repl)`
/// if the char is a Spanish/Valencian vowel with a diacritic, `ñ` or
/// `ü`; `None` means "passthrough unchanged".
///
/// Caller is responsible for NFD decomposition / combining-mark
/// filtering — for precomposed input we land here directly; for
/// decomposed input (base char first, combining marks later) the
/// combining marks have been filtered out by the time the base char
/// reaches this function.
///
/// `ñ → "ny"` per arg. convention; documented tradeoff in
/// `tests::documented_quirk_ascii_device_with_enye_does_not_match_enye_input`.
fn ascii_for(c: char) -> Option<&'static str> {
    Some(match c {
        // Spanish vowels with acute accent.
        'á' | 'Á' => "a",
        'é' | 'É' => "e",
        'í' | 'Í' => "i",
        'ó' | 'Ó' => "o",
        'ú' | 'Ú' => "u",
        // Valencian/Catalan open vowels with grave accent.
        'à' | 'À' => "a",
        'è' | 'È' => "e",
        'ò' | 'Ò' => "o",
        // ü (Spanish "güe", "güi", plus German loanwords).
        'ü' | 'Ü' => "u",
        // ñ itself is handled in normalize_for_match, not here: we
        // also need to recognize the NFD form (n + combining tilde).
        _ => return None,
    })
}

/// Is this code point a combining diacritical mark?
///
/// Covers the four Unicode blocks that carry the vast majority of
/// Spanish / extended-Latin combining marks. We do NOT pull in the
/// `unicode-properties` crate just for this — one char at a time isn't
/// a hot path, and these ranges cover everything realistic for a bot
/// that speaks Spanish (occasionally Valencian) and gets typed input
/// from Telegram IMEs.
///
/// Tradeoff: rare combining marks used outside the blocks below would
/// survive into the output unchanged. None of them are Spanish or
/// Valencian, so we ignore them.
fn is_combining_mark(c: char) -> bool {
    let cp = c as u32;
    // Combining Diacritical Marks (U+0300 – U+036F): acute, grave,
    // circumflex, tilde, macron, diaeresis, cedilla, etc.
    (0x0300..=0x036F).contains(&cp)
        // Combining Diacritical Marks Extended (U+1AB0 – U+1AFF).
        || (0x1AB0..=0x1AFF).contains(&cp)
        // Combining Diacritical Marks Supplement (U+1DC0 – U+1DFF).
        || (0x1DC0..=0x1DFF).contains(&cp)
        // Combining Diacritical Marks for Symbols (U+20D0 – U+20FF).
        || (0x20D0..=0x20FF).contains(&cp)
}

/// Normalize a string for accent/case-insensitive device-name matching.
///
/// Handles BOTH precomposed input (`á`, `é`, `ñ`) and decomposed input
/// (`a` + U+0301, `n` + U+0303) by:
///
///   1. Dropping any combining mark we encounter.
///   2. Special-casing `n` / `N` when the NEXT char is U+0303
///      (combining tilde) → emit `"ny"`. Same for the precomposed
///      `ñ` / `Ñ` we find in the iteration. Either way we preserve
///      the palatal distinction as the arg. digraph.
///
/// The peekable iterator lets us look one char ahead so the NFD ñ
/// case (`n` + ◌̃) emits `"ny"` instead of the wrong `"n"`.
/// At the end, lowercase the assembled string.
fn normalize_for_match(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        // Decomposed form: drop the combining marks (they're handled by
        // ascii_for via the base char that precedes them).
        if is_combining_mark(c) {
            continue;
        }
        // Precomposed ñ/Ñ (single codepoint).
        if c == 'ñ' || c == 'Ñ' {
            out.push_str("ny");
            continue;
        }
        // Decomposed ñ: 'n' or 'N' immediately followed by U+0303.
        // We have to peek because the combining tilde was the next char.
        if (c == 'n' || c == 'N')
            && chars.peek() == Some(&'\u{0303}')
        {
            out.push_str("ny");
            chars.next(); // consume the combining tilde so the loop doesn't see it
            continue;
        }
        // Spanish/Valencian precomposed chars go through the table;
        // everything else passes through unchanged.
        match ascii_for(c) {
            Some(repl) => out.push_str(repl),
            None => out.push(c),
        }
    }
    out.to_lowercase()
}

/// Detect a "enciende X" / "apaga X" intent in `text` and return
/// `(on, device_name)` if a command is present AND a known device
/// matches fuzzily.
///
/// Both sides are normalized (Spanish + Valencian diacritics stripped,
/// `ñ → ny`, case lowered, NFD combining forms handled) before
/// matching, so the user can type "enciende el salón" and still hit a
/// device registered as "salon" (zigbee2mqtt exposes ASCII-only names
/// by default).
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
    let lower = normalize_for_match(text);

    let on = if lower.contains("enciend") || lower.contains("prend") || lower.contains("activ") {
        true
    } else if lower.contains("apag") || lower.contains("desactiv") {
        false
    } else {
        return None;
    };

    for d in devices {
        let needle = normalize_for_match(&d.name);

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

    // ── normalize_for_match ────────────────────────────────────────────

    #[test]
    fn strips_vowel_tildes_and_lowercases() {
        assert_eq!(normalize_for_match("Salón"), "salon");
        assert_eq!(normalize_for_match("HABITACIÓN"), "habitacion");
        assert_eq!(normalize_for_match("Lüz"), "luz");
        assert_eq!(normalize_for_match("sofá"), "sofa");
    }

    #[test]
    fn maps_precomposed_enye_to_ny_digraph() {
        assert_eq!(normalize_for_match("baño"), "banyo");
        assert_eq!(normalize_for_match("PIÑA"), "pinya");
        assert_eq!(normalize_for_match("señal"), "senyal");
    }

    #[test]
    fn maps_decomposed_enye_to_ny_digraph() {
        // NFD form: 'n' + U+0303 (combining tilde). Some IMEs send this
        // instead of precomposed 'ñ'. Same result via the peek-ahead.
        assert_eq!(normalize_for_match("n\u{0303}"), "ny");
        assert_eq!(normalize_for_match("baN\u{0303}o"), "banyo");
    }

    #[test]
    fn leaves_ascii_untouched() {
        assert_eq!(normalize_for_match("hola luz salon"), "hola luz salon");
        assert_eq!(normalize_for_match(""), "");
        assert_eq!(normalize_for_match("LIGHTS"), "lights");
    }

    #[test]
    fn handles_valencian_open_vowels() {
        // à è ò — occasional Valencian/Catalan input.
        assert_eq!(normalize_for_match("família"), "familia");
        assert_eq!(normalize_for_match("ÀPAT"), "apat");
        assert_eq!(normalize_for_match("ès"), "es");
        // NFD form of "menjador" (Catalan for "dining room"): base
        // "a" followed by combining grave. Previously I wrote this
        // test with the grave attached to "j", which is malformed
        // NFD and got correctly dropped as dead code, leaving
        // "menjdor" instead of "menjador".
        assert_eq!(normalize_for_match("menja\u{0300}dor"), "menjador");
    }

    #[test]
    fn handles_nfd_decomposed_combining_marks() {
        // Precomposed "á" vs decomposed "a" + U+0301 should land at
        // the same normalized string.
        assert_eq!(normalize_for_match("Sal\u{0301}on"), "salon");
        assert_eq!(normalize_for_match("habitaci\u{0301}on"), "habitacion");
        // Multiple combining marks on one base (rare).
        assert_eq!(normalize_for_match("a\u{0301}\u{0308}"), "a");
    }

    // ── match_switch_command, plain ASCII (regression tests) ──────────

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

    // ── match_switch_command, accent-aware (the new behavior) ────────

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
    fn nfd_input_matches_ascii_device() {
        // User sends "enciende la luz del salón" but with `ó` as
        // `o` + U+0301 (combining acute) — NFD form.
        let devices = vec![dev("luz salon")];
        let text = "enciende la luz del sal\u{0301}on";
        let got = match_switch_command(text, &devices);
        assert_eq!(got, Some((true, "luz salon".to_string())));
    }

    #[test]
    fn valencian_open_vowels_in_input_match_ascii_device() {
        // User writes a Valencian spelling; device is ASCII. Should
        // still match because we strip à/è/ò.
        let devices = vec![dev("casa")];
        let got = match_switch_command("enciende la c\u{00e0}sa", &devices);
        assert_eq!(got, Some((true, "casa".to_string())));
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
        // `bano` will not match an input with `baño` (one becomes
        // "banyo", the other stays "bano"). If this ever bites us in
        // production, change `normalize_for_match` to map `ñ → n` and
        // this test will tell us if anything else broke.
        let devices = vec![dev("bano")];
        assert_eq!(
            match_switch_command("enciende el baño", &devices),
            None
        );
    }
}
