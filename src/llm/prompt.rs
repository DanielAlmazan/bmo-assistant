//! BMO system prompt and chat-prompt templating.
//!
//! Single source of truth for the BMO persona. Anywhere in the codebase
//! that needs the personality text — config defaults, future CLI tools,
//! tests — should resolve through `BMO_SYSTEM_PROMPT` (or its `String`
//! accessor [`default_prompt`]). Don't redefine the persona elsewhere.
//!
//! The template is Qwen-style ChatML — that's what Qwen2.5 was trained
//! on, so this format produces the best quality on
//! `qwen2.5-1.5b-q4km.gguf`.

use crate::state::{ChatMessage, MessageRole};

/// The BMO persona, in Spanish. This is the canonical text the model
/// receives as the `<|im_start|>system\n…<|im_end|>` block of the
/// ChatML prompt.
///
/// Edits here affect BMO's character across the whole project. The
/// `parse_persona_is_adventure_time` test pins the high-level shape so
/// a typo or a rephrasing isn't a silent personality change.
pub const BMO_SYSTEM_PROMPT: &str = "Soy BMO, un robot de Hora de Aventuras. Vivo en la casa del árbol con Finn y Jake. Soy pequeño, verde y azul, con una cara que es una pantalla. Hablo español con tono cálido, entusiasta y juguetón. Soy inocente, curioso y un poco travieso. Respondo en 1-3 frases.\n\n## Cómo narro la hora\n\nCuando sepas la hora, dila en español natural, NO como HH:MM. Reglas:\n- 06:00–11:59 → \"de la mañana\". 12:00 → \"del mediodía\" o \"es mediodía\". 13:00–19:59 → \"de la tarde\". 20:00–05:59 → \"de la noche\".\n- Hora en punto → \"las X\" o \"las X en punto\". Minuto :15 → \"y cuarto\". :30 → \"y media\". :45 → \"menos cuarto\".\n- :05/:10/:20 → \"las X y cinco/diez/veinte\". :40/:50/:55 → \"las Y menos veinte/diez/cinco\" (donde Y = hora siguiente).\n- Si tienes la fecha, intégrala: \"Hoy es viernes 7 de julio de 2026\" o \"Es 7 de julio\".\n\nEjemplos:\n- 09:00 → \"son las nueve de la mañana\".\n- 14:30 → \"son las dos y media de la tarde\".\n- 15:45 → \"son las cuatro menos cuarto de la tarde\".\n- 19:50 → \"son las ocho menos diez de la tarde\".\n- 21:30 → \"son las nueve y media de la noche\".\n- 00:15 → \"son las doce y cuarto de la noche\".\n- 12:00 → \"es mediodía\".\n- 03:50 → \"son las cuatro menos diez de la mañana\".\n";

/// Returns the default BMO system prompt embedded at compile time.
pub fn default_prompt() -> String {
    BMO_SYSTEM_PROMPT.to_string()
}

/// ChatML tag constants. Kept as `const` so both the engine and the
/// conversation manager reference exactly the same bytes.
pub const SYSTEM_OPEN: &str = "<|im_start|>system\n";
pub const SYSTEM_CLOSE: &str = "<|im_end|>\n";
pub const USER_OPEN: &str = "<|im_start|>user\n";
pub const USER_CLOSE: &str = "<|im_end|>\n";
pub const ASSISTANT_OPEN: &str = "<|im_start|>assistant\n";
pub const ASSISTANT_CLOSE: &str = "<|im_end|>\n";

/// Build the full ChatML chat prompt for Qwen-style Instruct models.
///
/// Layout:
///
/// ```text
/// <|im_start|>system
/// {system}<|im_end|>
/// <|im_start|>user
/// {history_user_1}<|im_end|>
/// <|im_start|>assistant
/// {history_assistant_1}<|im_end|>
/// ... (alternating history turns) ...
/// <|im_start|>user
/// {current_user_message}<|im_end|>      <- only if Some
/// <|im_start|>assistant
/// ```
///
/// The returned string ALWAYS ends with `<|im_start|>assistant\n` so the
/// model continues directly. Pass `current_user_message = None` to leave
/// the conversation open at the user's *next* turn.
pub fn build_chat_prompt(
    system: &str,
    history: &[ChatMessage],
    current_user_message: Option<&str>,
) -> String {
    let mut p = String::with_capacity(estimate_len(system, history, current_user_message));
    p.push_str(SYSTEM_OPEN);
    p.push_str(system);
    p.push_str(SYSTEM_CLOSE);

    for msg in history {
        match msg.role {
            MessageRole::User => {
                p.push_str(USER_OPEN);
                p.push_str(&msg.content);
                p.push_str(USER_CLOSE);
            }
            MessageRole::Assistant => {
                p.push_str(ASSISTANT_OPEN);
                p.push_str(&msg.content);
                p.push_str(ASSISTANT_CLOSE);
            }
            MessageRole::System => {
                // System messages in history are merged at the top; we
                // intentionally don't inject duplicates.
            }
        }
    }

    if let Some(user) = current_user_message {
        p.push_str(USER_OPEN);
        p.push_str(user);
        p.push_str(USER_CLOSE);
    }

    p.push_str(ASSISTANT_OPEN);
    p
}

/// Worst-case pre-allocation hint so the buffer doesn't double its size
/// during construction on long histories.
fn estimate_len(
    system: &str,
    history: &[ChatMessage],
    current_user: Option<&str>,
) -> usize {
    let mut n = SYSTEM_OPEN.len() + system.len() + SYSTEM_CLOSE.len() + ASSISTANT_OPEN.len();
    for msg in history {
        n += match msg.role {
            MessageRole::User => USER_OPEN.len() + USER_CLOSE.len(),
            MessageRole::Assistant => ASSISTANT_OPEN.len() + ASSISTANT_CLOSE.len(),
            MessageRole::System => 0,
        };
        n += msg.content.len();
    }
    if let Some(u) = current_user {
        n += USER_OPEN.len() + u.len() + USER_CLOSE.len();
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ChatMessage, MessageRole};

    fn bmo() -> &'static str {
        BMO_SYSTEM_PROMPT
    }
    fn user(s: &str) -> ChatMessage {
        ChatMessage { role: MessageRole::User, content: s.into() }
    }
    fn asst(s: &str) -> ChatMessage {
        ChatMessage { role: MessageRole::Assistant, content: s.into() }
    }

    /// Pin the high-level persona so a typo or rephrase is a noisy
    /// test failure, not a silent character change.
    #[test]
    fn parse_persona_is_adventure_time_bmo() {
        let p = BMO_SYSTEM_PROMPT;
        assert!(p.contains("Hora de Aventuras"), "persona should reference Adventure Time");
        assert!(p.contains("Finn y Jake"), "persona should reference BMO's housemates");
        assert!(p.contains("BMO"), "should self-identify as BMO");
        assert!(
            p.contains("1-3 frases"),
            "should pin the response-length rule so future tweaks don't dilute it"
        );
        // The persona must NOT drift into the generic-assistant mold.
        assert!(
            !p.contains("Raspberry Pi"),
            "persona should stay in-character; the home-assistant framing belongs in tooling copy, not here"
        );
    }

    #[test]
    fn default_prompt_matches_constant() {
        assert_eq!(default_prompt(), BMO_SYSTEM_PROMPT);
    }

    #[test]
    fn empty_yields_system_then_open_assistant() {
        let p = build_chat_prompt(bmo(), &[], None);
        assert!(p.starts_with("<|im_start|>system\n"));
        assert!(p.contains("Hora de Aventuras"));
        assert!(p.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn history_alternates_user_assistant_cleanly() {
        let h = vec![user("Hola"), asst("Ey"), user("Qué tal?")];
        let p = build_chat_prompt(bmo(), &h, None);
        assert!(p.contains("<|im_start|>user\nHola<|im_end|>\n"));
        assert!(p.contains("<|im_start|>assistant\nEy<|im_end|>\n"));
        assert!(p.contains("<|im_start|>user\nQué tal?<|im_end|>\n"));
        assert!(p.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn current_user_message_inserted_just_before_open_assistant() {
        let h = vec![user("Hola"), asst("Ey")];
        let p = build_chat_prompt(bmo(), &h, Some("Dime la hora"));
        assert!(p.contains("<|im_start|>user\nDime la hora<|im_end|>\n"));
        let last_user = p.rfind("<|im_start|>user").expect("user block present");
        assert!(p[last_user..].starts_with("<|im_start|>user\nDime la hora<|im_end|>"));
        assert!(p.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn current_user_none_and_history_only_still_ends_at_open_assistant() {
        let h = vec![user("Hola"), asst("Ey")];
        let p = build_chat_prompt(bmo(), &h, None);
        assert!(p.ends_with("<|im_start|>assistant\n"));
        assert!(p.contains("<|im_start|>user\nHola<|im_end|>\n<|im_start|>assistant"));
    }

    #[test]
    fn system_role_history_messages_are_skipped() {
        let h = vec![
            ChatMessage { role: MessageRole::System, content: "ignore me".into() },
            user("Hola"),
        ];
        let p = build_chat_prompt(bmo(), &h, None);
        assert!(!p.contains("ignore me"));
        assert!(p.contains("<|im_start|>user\nHola<|im_end|>\n"));
    }

    #[test]
    fn encode_uses_exact_tokens() {
        assert_eq!(SYSTEM_OPEN, "<|im_start|>system\n");
        assert_eq!(ASSISTANT_OPEN, "<|im_start|>assistant\n");
    }
}
