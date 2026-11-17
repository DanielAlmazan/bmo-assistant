//! Allow-list enforcement for the Telegram bot.
//!
//! The IDs are personal data, so they live in the environment (`.env`, next
//! to `BMO_TELEGRAM_TOKEN`), never in the source:
//!
//! - `BMO_TELEGRAM_ALLOWED_USERS`: user IDs allowed to talk to the bot.
//! - `BMO_TELEGRAM_ALERT_CHATS`: chats (usually a group, negative ID) that
//!   receive proactive cat alerts.
//!
//! Both are lists separated by commas or spaces; `_` digit separators are
//! accepted. They are read once, on first use (after `dotenvy` loaded `.env`).

use std::sync::OnceLock;

/// Environment variable holding the allowed Telegram user IDs.
pub const ALLOWED_USERS_ENV: &str = "BMO_TELEGRAM_ALLOWED_USERS";
/// Environment variable holding the chats that receive cat alerts.
pub const ALERT_CHATS_ENV: &str = "BMO_TELEGRAM_ALERT_CHATS";

static ALLOWED_USER_IDS: OnceLock<Vec<i64>> = OnceLock::new();
static ALERT_CHAT_IDS: OnceLock<Vec<i64>> = OnceLock::new();

/// Parses a list of Telegram IDs. Invalid entries are skipped and returned
/// separately so the caller can report them.
pub fn parse_ids(raw: &str) -> (Vec<i64>, Vec<String>) {
    let mut ids = Vec::new();
    let mut invalid = Vec::new();
    for item in raw.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()) {
        match item.replace('_', "").parse::<i64>() {
            Ok(id) => ids.push(id),
            Err(_) => invalid.push(item.to_string()),
        }
    }
    (ids, invalid)
}

fn load(var: &str) -> Vec<i64> {
    let raw = std::env::var(var).unwrap_or_default();
    let (ids, invalid) = parse_ids(&raw);
    if !invalid.is_empty() {
        tracing::warn!(var, count = invalid.len(), "ignoring invalid Telegram IDs");
    }
    if ids.is_empty() {
        tracing::warn!(var, "no Telegram IDs configured");
    }
    ids
}

/// Allowed Telegram user IDs, from `BMO_TELEGRAM_ALLOWED_USERS`.
pub fn allowed_user_ids() -> &'static [i64] {
    ALLOWED_USER_IDS.get_or_init(|| load(ALLOWED_USERS_ENV))
}

/// Returns `true` if `user_id` is on the bot's allowlist.
pub fn is_allowed(user_id: i64) -> bool {
    allowed_user_ids().contains(&user_id)
}

/// Chats that receive proactive cat alerts, from `BMO_TELEGRAM_ALERT_CHATS`.
pub fn alert_chat_ids() -> &'static [i64] {
    ALERT_CHAT_IDS.get_or_init(|| load(ALERT_CHATS_ENV))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commas_spaces_and_digit_separators() {
        let (ids, invalid) = parse_ids("12345, 67_890  -1_000_000_001");
        assert_eq!(ids, vec![12345, 67890, -1_000_000_001]);
        assert!(invalid.is_empty());
    }

    #[test]
    fn empty_list_allows_nobody() {
        assert_eq!(parse_ids("").0, Vec::<i64>::new());
        assert_eq!(parse_ids(" , ").0, Vec::<i64>::new());
    }

    #[test]
    fn invalid_entries_are_reported_not_kept() {
        let (ids, invalid) = parse_ids("42,abc,7x");
        assert_eq!(ids, vec![42]);
        assert_eq!(invalid, vec!["abc".to_string(), "7x".to_string()]);
    }
}
