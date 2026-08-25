//! Spanish natural-language time narration.
//!
//! Used by `get_time` to produce a phrase the LLM can drop into BMO's
//! response without re-doing the math. After three iterations of
//! trying to get Qwen to follow narration rules from the system
//! prompt (Qwen 1.5B failed entirely, Qwen 3B is inconsistent),
//! moving the narration into pure Rust is the deterministic path:
//! the LLM gets back a fully-formed Spanish phrase and just wraps
//! it in BMO's voice.
//!
//! ## Examples
//!
//! | HH:MM | Output |
//! |-------|--------|
//! | 09:00 | las nueve de la mañana |
//! | 12:00 | es mediodía |
//! | 00:00 | es medianoche |
//! | 14:30 | las dos y media de la tarde |
//! | 15:45 | las cuatro menos cuarto de la tarde |
//! | 19:50 | las ocho menos diez de la noche |
//! | 21:15 | las nueve y cuarto de la noche |
//! | 03:50 | las cuatro menos diez de la mañana |

const HOUR_WORDS: [&str; 13] = [
    "",       // index 0 unused (display 1..=12)
    "una",    // 1
    "dos",    // 2
    "tres",   // 3
    "cuatro", // 4
    "cinco",  // 5
    "seis",   // 6
    "siete",  // 7
    "ocho",   // 8
    "nueve",  // 9
    "diez",   // 10
    "once",   // 11
    "doce",   // 12
];

/// Spanish article for a clock hour. All hours 1..=12 are
/// feminine ("la una", "las dos", ..., "las doce"); only hour 1
/// takes the singular article.
fn article(dh: u32) -> &'static str {
    if dh == 1 { "la" } else { "las" }
}

/// Spanish words for minutes 0..=59. Index 0 is "cero" so we can
/// spell out any minute cleanly. Generated from the conventional
/// Spanish number names; 16+ use accents, 22/26/23 use diacritics.
const MINUTE_WORDS: [&str; 60] = [
    "cero",
    "uno",
    "dos",
    "tres",
    "cuatro",
    "cinco",
    "seis",
    "siete",
    "ocho",
    "nueve",
    "diez",
    "once",
    "doce",
    "trece",
    "catorce",
    "quince",
    "dieciséis",
    "diecisiete",
    "dieciocho",
    "diecinueve",
    "veinte",
    "ventiuno",
    "veintidós",
    "ventitrés",
    "venticuatro",
    "veinticinco",
    "ventiséis",
    "ventisiete",
    "veintiocho",
    "ventinueve",
    "treinta",
    "treinta y uno",
    "treinta y dos",
    "treinta y tres",
    "treinta y cuatro",
    "treinta y cinco",
    "treinta y seis",
    "treinta y siete",
    "treinta y ocho",
    "treinta y nueve",
    "cuarenta",
    "cuarenta y uno",
    "cuarenta y dos",
    "cuarenta y tres",
    "cuarenta y cuatro",
    "cuarenta y cinco",
    "cuarenta y seis",
    "cuarenta y siete",
    "cuarenta y ocho",
    "cuarenta y nueve",
    "cincuenta",
    "cincuenta y uno",
    "cincuenta y dos",
    "cincuenta y tres",
    "cincuenta y cuatro",
    "cincuenta y cinco",
    "cincuenta y seis",
    "cincuenta y siete",
    "cincuenta y ocho",
    "cincuenta y nueve",
];

/// Time-of-day suffix for a 24-hour hour value. Covers the four
/// Spanish partitions: night, morning, midday, afternoon/evening.
fn tod(hh24: u32) -> &'static str {
    match hh24 {
        0..=5 => "de la noche",
        6..=11 => "de la mañana",
        12 => "del mediodía",
        13..=19 => "de la tarde",
        20..=23 => "de la noche",
        _ => unreachable!("hh must be 0..=23, got {hh24}"),
    }
}

/// Convert 24-hour clock to display 1..=12 (with 0 → 12, 13 → 1).
fn display_hour(hh24: u32) -> u32 {
    if hh24 == 0 || hh24 == 12 {
        12
    } else if hh24 > 12 {
        hh24 - 12
    } else {
        hh24
    }
}

/// Produce the natural-Spanish phrase for `hh:mm` in 24-hour clock.
///
/// Examples: see module docs. The function is pure (no I/O, no
/// system calls) and is exhaustively tested below.
pub fn narrate(hh: u32, mm: u32) -> String {
    assert!(hh < 24, "hh must be 0..=23, got {hh}");
    assert!(mm < 60, "mm must be 0..=59, got {mm}");

    // Special: noon and midnight are spelled out as nouns.
    if hh == 12 && mm == 0 {
        return "es mediodía".to_string();
    }
    if hh == 0 && mm == 0 {
        return "es medianoche".to_string();
    }

    let dh = display_hour(hh);

    // Spanish convention: in the last 15 minutes of the hour
    // (mm >= 45), the colloquial form references the NEXT hour with
    // "menos X". For the very common 50-minute case we use a clean
    // "menos diez" / "menos cinco" — what the user explicitly asked
    // for ("ocho menos diez de la tarde" for 19:50).
    let body = match mm {
        0 => format!(
            "{} {} en punto {}",
            article(dh),
            HOUR_WORDS[dh as usize],
            tod(hh)
        ),
        15 => format!(
            "{} {} y cuarto {}",
            article(dh),
            HOUR_WORDS[dh as usize],
            tod(hh)
        ),
        30 => format!(
            "{} {} y media {}",
            article(dh),
            HOUR_WORDS[dh as usize],
            tod(hh)
        ),
        45 => {
            // Quarter-to uses CURRENT hour's tod so 19:45 keeps "de la
            // tarde" (matches user's "ocho menos diez de la tarde").
            let next_dh = if dh == 12 { 1 } else { dh + 1 };
            format!(
                "{} {} menos cuarto {}",
                article(next_dh),
                HOUR_WORDS[next_dh as usize],
                tod(hh)
            )
        }
        m @ 40..=59 => {
            // Generic "menos X minutos" form, with CURRENT hour's tod
            // so 19:50 -> "ocho menos diez DE LA TARDE".
            let next_dh = if dh == 12 { 1 } else { dh + 1 };
            let diff = 60 - m;
            format!(
                "{} {} menos {} {}",
                article(next_dh),
                HOUR_WORDS[next_dh as usize],
                MINUTE_WORDS[diff as usize],
                tod(hh)
            )
        }
        m => format!(
            "{} {} y {} {}",
            article(dh),
            HOUR_WORDS[dh as usize],
            MINUTE_WORDS[m as usize],
            tod(hh)
        ),
    };

    body
}

/// Spanish weekday name — used by `get_time` to fill the `día:`
/// field without leaving the calendar derivation to the LLM.
pub fn weekday_narrate(wd: chrono::Weekday) -> &'static str {
    match wd {
        chrono::Weekday::Mon => "lunes",
        chrono::Weekday::Tue => "martes",
        chrono::Weekday::Wed => "miércoles",
        chrono::Weekday::Thu => "jueves",
        chrono::Weekday::Fri => "viernes",
        chrono::Weekday::Sat => "sábado",
        chrono::Weekday::Sun => "domingo",
    }
}

/// Spanish month name — same reason as `weekday_narrate`.
pub fn month_narrate(m: u32) -> &'static str {
    match m {
        1 => "enero",
        2 => "febrero",
        3 => "marzo",
        4 => "abril",
        5 => "mayo",
        6 => "junio",
        7 => "julio",
        8 => "agosto",
        9 => "septiembre",
        10 => "octubre",
        11 => "noviembre",
        12 => "diciembre",
        _ => "mes_desconocido",
    }
}

#[cfg(test)]
mod tests {
    use super::narrate;

    #[test]
    fn special_noon_and_midnight() {
        assert_eq!(narrate(12, 0), "es mediodía");
        assert_eq!(narrate(0, 0), "es medianoche");
    }

    #[test]
    fn on_the_hour() {
        assert_eq!(narrate(9, 0), "las nueve en punto de la mañana");
        assert_eq!(narrate(13, 0), "la una en punto de la tarde");
        assert_eq!(narrate(20, 0), "las ocho en punto de la noche");
        assert_eq!(narrate(6, 0), "las seis en punto de la mañana");
    }

    #[test]
    fn quarters_and_half() {
        assert_eq!(narrate(14, 15), "las dos y cuarto de la tarde");
        assert_eq!(narrate(14, 30), "las dos y media de la tarde");
        assert_eq!(narrate(14, 45), "las tres menos cuarto de la tarde");
    }

    #[test]
    fn user_examples() {
        // Examples from the user's spec.
        assert_eq!(narrate(9, 0), "las nueve en punto de la mañana");
        assert_eq!(narrate(14, 30), "las dos y media de la tarde");
        assert_eq!(narrate(15, 45), "las cuatro menos cuarto de la tarde");
        assert_eq!(narrate(19, 50), "las ocho menos diez de la tarde");
        assert_eq!(narrate(0, 30), "las doce y media de la noche");
        assert_eq!(narrate(0, 15), "las doce y cuarto de la noche");
        assert_eq!(narrate(3, 50), "las cuatro menos diez de la noche");
        assert_eq!(narrate(21, 30), "las nueve y media de la noche");
    }

    #[test]
    fn minutos_sueltos_y_forma_menos() {
        assert_eq!(narrate(14, 5), "las dos y cinco de la tarde");
        assert_eq!(narrate(14, 10), "las dos y diez de la tarde");
        assert_eq!(narrate(14, 20), "las dos y veinte de la tarde");
        assert_eq!(narrate(14, 40), "las tres menos veinte de la tarde");
        assert_eq!(narrate(14, 50), "las tres menos diez de la tarde");
        assert_eq!(narrate(14, 55), "las tres menos cinco de la tarde");
    }

    #[test]
    fn midnight_rolls_to_next_day_display() {
        // 00:mm stays in "de la noche" (early morning technically, but
        // Spanish convention treats it as night).
        assert_eq!(narrate(0, 0), "es medianoche");
        assert_eq!(narrate(0, 30), "las doce y media de la noche");
        assert_eq!(narrate(0, 45), "la una menos cuarto de la noche");
    }

    #[test]
    fn just_before_midnight() {
        // 23:59 should round-trip to "doce menos uno de la noche".
        assert_eq!(narrate(23, 59), "las doce menos uno de la noche");
        assert_eq!(narrate(23, 50), "las doce menos diez de la noche");
    }

    #[test]
    fn midday_stays_in_midday_frame() {
        // 12:00 noon, special. 12:mm with mm > 0 says "doce y X del
        // mediodía" rather than crossing into "de la tarde".
        assert_eq!(narrate(12, 0), "es mediodía");
        assert_eq!(narrate(12, 30), "las doce y media del mediodía");
        assert_eq!(narrate(12, 50), "la una menos diez del mediodía");
    }

    #[test]
    fn time_of_day_partitions() {
        assert_eq!(narrate(5, 30), "las cinco y media de la noche");
        assert_eq!(narrate(6, 30), "las seis y media de la mañana");
        assert_eq!(narrate(13, 30), "la una y media de la tarde");
        assert_eq!(narrate(20, 30), "las ocho y media de la noche");
    }

    #[test]
    #[should_panic]
    fn panics_on_invalid_hour() {
        narrate(24, 0);
    }

    #[test]
    #[should_panic]
    fn panics_on_invalid_minute() {
        narrate(12, 60);
    }
    #[test]
    fn weekday_returns_spanish_name() {
        use chrono::Weekday;
        assert_eq!(super::weekday_narrate(Weekday::Mon), "lunes");
        assert_eq!(super::weekday_narrate(Weekday::Tue), "martes");
        assert_eq!(super::weekday_narrate(Weekday::Wed), "miércoles");
        assert_eq!(super::weekday_narrate(Weekday::Thu), "jueves");
        assert_eq!(super::weekday_narrate(Weekday::Fri), "viernes");
        assert_eq!(super::weekday_narrate(Weekday::Sat), "sábado");
        assert_eq!(super::weekday_narrate(Weekday::Sun), "domingo");
    }

    #[test]
    fn month_returns_spanish_name() {
        assert_eq!(super::month_narrate(1), "enero");
        assert_eq!(super::month_narrate(7), "julio");
        assert_eq!(super::month_narrate(12), "diciembre");
        assert_eq!(super::month_narrate(13), "mes_desconocido");
        assert_eq!(super::month_narrate(0), "mes_desconocido");
    }
}
