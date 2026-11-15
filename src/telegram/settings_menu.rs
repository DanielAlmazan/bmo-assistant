//! Telegram front-end for [`crate::settings`]: `/ajustes` shows the
//! current state with inline buttons, `/horario` and `/intervalo` set the
//! values that don't fit in a button. Pure parsing and rendering only; the
//! bot layer performs the I/O.

use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup};

use crate::settings::{
    AlertSchedule, CAT_CONFIDENCE_PERCENT_RANGE, MAX_ALERT_COOLDOWN_MINUTES, RuntimeSettings,
    SettingsPatch, parse_hhmm,
};

/// Prefix of every callback payload owned by this menu.
const CALLBACK_PREFIX: &str = "ajustes:";
/// Values cycled by the cooldown button, in minutes.
const COOLDOWN_STEPS: [u32; 7] = [0, 5, 10, 15, 30, 60, 120];
/// Values cycled by the confidence button, in percent.
const CONFIDENCE_STEPS: [u8; 6] = [40, 50, 60, 70, 80, 90];

/// A recognised settings command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCommand {
    /// `/ajustes`: show the menu.
    Show,
    /// `/horario …`: change the alert window.
    Schedule(ScheduleArg),
    /// `/intervalo N`: minimum minutes between alerts.
    Cooldown(u32),
    /// `/confianza N`: minimum cat confidence in percent.
    Confidence(u8),
}

/// Argument of `/horario`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleArg {
    /// `siempre`/`off`: alerts at any time.
    Always,
    /// `HH:MM-HH:MM`: restrict alerts to this window.
    Window(AlertSchedule),
}

/// Help shown when a settings command has a malformed argument.
pub const USAGE: &str = "Usa:\n\
    • /ajustes — ver y cambiar ajustes\n\
    • /horario 09:00-23:00 — avisar solo en esa franja\n\
    • /horario siempre — avisar a cualquier hora\n\
    • /intervalo 10 — mínimo de minutos entre avisos (0 = sin límite)\n\
    • /confianza 70 — confianza mínima para contar un gato (10–95 %)";

/// Parse `text` as a settings command. `None` means "not a settings
/// command"; `Some(Err(_))` means it was one but the argument is invalid.
pub fn parse_settings_command(text: &str) -> Option<Result<SettingsCommand, String>> {
    let text = text.trim();
    let (head, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    // Group chats append the bot username: `/ajustes@bmo_ejemplo_bot`.
    let command = head.split('@').next().unwrap_or(head).to_lowercase();
    let arg = rest.trim();
    match command.as_str() {
        "/ajustes" | "/settings" => Some(Ok(SettingsCommand::Show)),
        "/horario" => Some(parse_schedule_arg(arg).map(SettingsCommand::Schedule)),
        "/intervalo" => Some(parse_cooldown_arg(arg).map(SettingsCommand::Cooldown)),
        "/confianza" => Some(parse_confidence_arg(arg).map(SettingsCommand::Confidence)),
        _ => None,
    }
}

fn parse_schedule_arg(arg: &str) -> Result<ScheduleArg, String> {
    let lowered = arg.to_lowercase();
    if matches!(
        lowered.as_str(),
        "siempre" | "off" | "no" | "todo el dia" | "todo el día"
    ) {
        return Ok(ScheduleArg::Always);
    }
    let (start, end) = arg
        .split_once(['-', '–'])
        .ok_or_else(|| format!("Formato de horario no válido.\n\n{USAGE}"))?;
    let start = parse_hhmm(start)
        .ok_or_else(|| format!("Hora de inicio no válida: «{}».", start.trim()))?;
    let end = parse_hhmm(end).ok_or_else(|| format!("Hora de fin no válida: «{}».", end.trim()))?;
    if start == end {
        return Err("El inicio y el fin del horario deben ser distintos.".into());
    }
    Ok(ScheduleArg::Window(AlertSchedule {
        enabled: true,
        start,
        end,
    }))
}

fn parse_cooldown_arg(arg: &str) -> Result<u32, String> {
    let digits = arg
        .trim_end_matches(|c: char| c.is_alphabetic() || c.is_whitespace())
        .trim();
    let minutes: u32 = digits
        .parse()
        .map_err(|_| format!("Indica los minutos con un número.\n\n{USAGE}"))?;
    if minutes > MAX_ALERT_COOLDOWN_MINUTES {
        return Err(format!(
            "El intervalo máximo es {MAX_ALERT_COOLDOWN_MINUTES} minutos."
        ));
    }
    Ok(minutes)
}

fn parse_confidence_arg(arg: &str) -> Result<u8, String> {
    let digits = arg.trim().trim_end_matches('%').trim();
    let percent: u8 = digits
        .parse()
        .map_err(|_| format!("Indica el porcentaje con un número.\n\n{USAGE}"))?;
    if !CAT_CONFIDENCE_PERCENT_RANGE.contains(&percent) {
        return Err(format!(
            "La confianza debe estar entre {} y {} %.",
            CAT_CONFIDENCE_PERCENT_RANGE.start(),
            CAT_CONFIDENCE_PERCENT_RANGE.end()
        ));
    }
    Ok(percent)
}

/// Patch produced by a parsed `/horario`, `/intervalo` or `/confianza` command.
pub fn command_patch(
    command: &SettingsCommand,
    current: &RuntimeSettings,
) -> Option<SettingsPatch> {
    match command {
        SettingsCommand::Show => None,
        SettingsCommand::Schedule(ScheduleArg::Always) => Some(SettingsPatch {
            alert_schedule: Some(AlertSchedule {
                enabled: false,
                ..current.alert_schedule
            }),
            ..SettingsPatch::default()
        }),
        SettingsCommand::Schedule(ScheduleArg::Window(schedule)) => Some(SettingsPatch {
            alert_schedule: Some(*schedule),
            ..SettingsPatch::default()
        }),
        SettingsCommand::Cooldown(minutes) => Some(SettingsPatch {
            alert_cooldown_minutes: Some(*minutes),
            ..SettingsPatch::default()
        }),
        SettingsCommand::Confidence(percent) => Some(SettingsPatch {
            cat_min_confidence_percent: Some(*percent),
            ..SettingsPatch::default()
        }),
    }
}

/// Patch for a button press, or `None` if `data` is not one of ours.
pub fn callback_patch(data: &str, current: &RuntimeSettings) -> Option<SettingsPatch> {
    let action = data.strip_prefix(CALLBACK_PREFIX)?;
    let mut patch = SettingsPatch::default();
    match action {
        "deteccion" => patch.cat_detection = Some(!current.cat_detection),
        "confianza" => {
            patch.cat_min_confidence_percent =
                Some(next_confidence(current.cat_min_confidence_percent));
        }
        "personas" => patch.ignore_cats_on_person = Some(!current.ignore_cats_on_person),
        "avisos" => patch.cat_alerts = Some(!current.cat_alerts),
        "sonido" => patch.confirm_chime = Some(!current.confirm_chime),
        "horario" => {
            patch.alert_schedule = Some(AlertSchedule {
                enabled: !current.alert_schedule.enabled,
                ..current.alert_schedule
            });
        }
        "intervalo" => {
            patch.alert_cooldown_minutes = Some(next_cooldown(current.alert_cooldown_minutes));
        }
        _ => return None,
    }
    Some(patch)
}

/// Next confidence step after `current`, wrapping to the lowest.
fn next_confidence(current: u8) -> u8 {
    CONFIDENCE_STEPS
        .iter()
        .copied()
        .find(|step| *step > current)
        .unwrap_or(CONFIDENCE_STEPS[0])
}

/// Next cooldown step after `current`, wrapping to `0`.
fn next_cooldown(current: u32) -> u32 {
    COOLDOWN_STEPS
        .iter()
        .copied()
        .find(|step| *step > current)
        .unwrap_or(0)
}

fn on_off(value: bool) -> &'static str {
    if value { "✅ Sí" } else { "⛔ No" }
}

fn schedule_label(schedule: &AlertSchedule) -> String {
    if schedule.enabled {
        format!(
            "{}–{}",
            schedule.start.format("%H:%M"),
            schedule.end.format("%H:%M")
        )
    } else {
        "a cualquier hora".to_string()
    }
}

fn cooldown_label(minutes: u32) -> String {
    match minutes {
        0 => "sin límite".to_string(),
        m if m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{m} min"),
    }
}

/// Human-readable summary shown above the buttons.
pub fn summary_text(settings: &RuntimeSettings, vision_available: bool) -> String {
    let mut text = format!(
        "⚙️ Ajustes de BMO\n\n\
         🐈 Detección de gatos: {}\n\
         🎯 Confianza mínima: {} %\n\
         🧍 Ignorar gatos sobre personas: {}\n\
         🔔 Avisos por Telegram: {}\n\
         🕘 Horario de avisos: {}\n\
         ⏱ Mínimo entre avisos: {}\n\
         🎵 Sonido de confirmación: {}",
        on_off(settings.cat_detection),
        settings.cat_min_confidence_percent,
        on_off(settings.ignore_cats_on_person),
        on_off(settings.cat_alerts),
        schedule_label(&settings.alert_schedule),
        cooldown_label(settings.alert_cooldown_minutes),
        on_off(settings.confirm_chime),
    );
    if !vision_available {
        text.push_str(
            "\n\n⚠️ La visión no está en marcha: los ajustes se guardan, \
             pero no tendrán efecto hasta que arranque.",
        );
    }
    text.push_str(
        "\n\nCambia el horario con /horario 09:00-23:00 o /horario siempre, \
         y la confianza con /confianza 70.",
    );
    text
}

/// Inline keyboard reflecting `settings`.
pub fn keyboard(settings: &RuntimeSettings) -> InlineKeyboardMarkup {
    let button = |label: String, action: &str| {
        InlineKeyboardButton::callback(label, format!("{CALLBACK_PREFIX}{action}"))
    };
    let schedule_button = if settings.alert_schedule.enabled {
        format!("🕘 Horario: {}", schedule_label(&settings.alert_schedule))
    } else {
        format!(
            "🕘 Activar horario {}",
            schedule_label(&AlertSchedule {
                enabled: true,
                ..settings.alert_schedule
            })
        )
    };
    InlineKeyboardMarkup::new([
        vec![button(
            format!("🐈 Detección: {}", on_off(settings.cat_detection)),
            "deteccion",
        )],
        vec![
            button(
                format!("🎯 Confianza: {} %", settings.cat_min_confidence_percent),
                "confianza",
            ),
            button(
                format!(
                    "🧍 Ignorar en personas: {}",
                    on_off(settings.ignore_cats_on_person)
                ),
                "personas",
            ),
        ],
        vec![button(
            format!("🔔 Avisos: {}", on_off(settings.cat_alerts)),
            "avisos",
        )],
        vec![button(schedule_button, "horario")],
        vec![button(
            format!(
                "⏱ Mínimo entre avisos: {}",
                cooldown_label(settings.alert_cooldown_minutes)
            ),
            "intervalo",
        )],
        vec![button(
            format!(
                "🎵 Sonido de confirmación: {}",
                on_off(settings.confirm_chime)
            ),
            "sonido",
        )],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    fn t(hours: u32, minutes: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(hours, minutes, 0).expect("valid test time")
    }

    #[test]
    fn recognises_commands_with_bot_suffix() {
        assert_eq!(
            parse_settings_command("/ajustes@bmo_ejemplo_bot"),
            Some(Ok(SettingsCommand::Show))
        );
        assert_eq!(parse_settings_command("hola BMO"), None);
        assert_eq!(parse_settings_command("/start"), None);
    }

    #[test]
    fn parses_schedule_windows_and_always() {
        assert_eq!(
            parse_settings_command("/horario 9-23"),
            Some(Ok(SettingsCommand::Schedule(ScheduleArg::Window(
                AlertSchedule {
                    enabled: true,
                    start: t(9, 0),
                    end: t(23, 0),
                }
            ))))
        );
        assert_eq!(
            parse_settings_command("/horario 22:30 – 07:00"),
            Some(Ok(SettingsCommand::Schedule(ScheduleArg::Window(
                AlertSchedule {
                    enabled: true,
                    start: t(22, 30),
                    end: t(7, 0),
                }
            ))))
        );
        assert_eq!(
            parse_settings_command("/horario Siempre"),
            Some(Ok(SettingsCommand::Schedule(ScheduleArg::Always)))
        );
    }

    #[test]
    fn rejects_bad_schedule_and_cooldown_arguments() {
        assert!(matches!(parse_settings_command("/horario"), Some(Err(_))));
        assert!(matches!(
            parse_settings_command("/horario 25-3"),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_settings_command("/horario 9-9"),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_settings_command("/intervalo diez"),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_settings_command("/intervalo 5000"),
            Some(Err(_))
        ));
    }

    #[test]
    fn parses_cooldown_with_optional_unit() {
        assert_eq!(
            parse_settings_command("/intervalo 15 min"),
            Some(Ok(SettingsCommand::Cooldown(15)))
        );
        assert_eq!(
            parse_settings_command("/intervalo 0"),
            Some(Ok(SettingsCommand::Cooldown(0)))
        );
    }

    #[test]
    fn always_keeps_previous_window_times() {
        let current = RuntimeSettings {
            alert_schedule: AlertSchedule {
                enabled: true,
                start: t(8, 0),
                end: t(22, 0),
            },
            ..RuntimeSettings::default()
        };
        let patch = command_patch(&SettingsCommand::Schedule(ScheduleArg::Always), &current)
            .expect("patch");
        let schedule = patch.alert_schedule.expect("schedule");
        assert!(!schedule.enabled);
        assert_eq!((schedule.start, schedule.end), (t(8, 0), t(22, 0)));
    }

    #[test]
    fn buttons_toggle_and_cycle() {
        let current = RuntimeSettings::default();
        assert_eq!(
            callback_patch("ajustes:deteccion", &current).and_then(|patch| patch.cat_detection),
            Some(false)
        );
        assert_eq!(
            callback_patch("ajustes:avisos", &current).and_then(|patch| patch.cat_alerts),
            Some(false)
        );
        assert_eq!(
            callback_patch("ajustes:sonido", &current).and_then(|patch| patch.confirm_chime),
            Some(false)
        );
        assert_eq!(
            callback_patch("ajustes:horario", &current)
                .and_then(|patch| patch.alert_schedule)
                .map(|schedule| schedule.enabled),
            Some(true)
        );
        assert_eq!(
            callback_patch("ajustes:intervalo", &current)
                .and_then(|patch| patch.alert_cooldown_minutes),
            Some(5)
        );
        assert_eq!(callback_patch("otra:cosa", &current), None);
        assert_eq!(callback_patch("ajustes:desconocido", &current), None);
    }

    #[test]
    fn parses_confidence_command() {
        assert_eq!(
            parse_settings_command("/confianza 70 %"),
            Some(Ok(SettingsCommand::Confidence(70)))
        );
        assert!(matches!(
            parse_settings_command("/confianza 5"),
            Some(Err(_))
        ));
        assert!(matches!(
            parse_settings_command("/confianza alta"),
            Some(Err(_))
        ));
    }

    #[test]
    fn confidence_and_person_buttons() {
        let current = RuntimeSettings::default();
        assert_eq!(
            callback_patch("ajustes:confianza", &current)
                .and_then(|patch| patch.cat_min_confidence_percent),
            Some(70)
        );
        assert_eq!(
            callback_patch("ajustes:personas", &current)
                .and_then(|patch| patch.ignore_cats_on_person),
            Some(false)
        );
        assert_eq!(next_confidence(90), 40);
        assert_eq!(next_confidence(65), 70);
    }

    #[test]
    fn cooldown_cycle_wraps_and_handles_custom_values() {
        assert_eq!(next_cooldown(0), 5);
        assert_eq!(next_cooldown(60), 120);
        assert_eq!(next_cooldown(120), 0);
        assert_eq!(next_cooldown(45), 60);
        assert_eq!(next_cooldown(500), 0);
    }

    #[test]
    fn summary_mentions_unavailable_vision() {
        let settings = RuntimeSettings::default();
        assert!(!summary_text(&settings, true).contains("⚠️"));
        assert!(summary_text(&settings, false).contains("⚠️"));
        assert!(summary_text(&settings, true).contains("a cualquier hora"));
    }
}
