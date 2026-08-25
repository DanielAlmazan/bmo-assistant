//! Allow-list enforcement for the Telegram bot. Pure logic, no I/O.
//!
//! Adding/removing a user is a one-line change here.

/// Hard-coded list of allowed Telegram user IDs. Anyone outside this
/// list gets the "Acceso denegado" reply.
/// Telegram user ID for the owner.
pub const OWNER_USER_ID: i64 = 111111111;

/// Telegram user ID for the second user.
pub const SECOND_USER_ID: i64 = 222222222;

/// Telegram group used for shared BMO notifications.
pub const BMO_ALERT_GROUP_CHAT_ID: i64 = -1_000_000_000;

const ALLOWED_USER_IDS: &[i64] = &[OWNER_USER_ID, SECOND_USER_ID];
const ALERT_CHAT_IDS: &[i64] = &[BMO_ALERT_GROUP_CHAT_ID];

/// Returns `true` if `user_id` is on the bot's allowlist.
pub fn is_allowed(user_id: i64) -> bool {
    ALLOWED_USER_IDS.contains(&user_id)
}

/// Returns a static reference to the current allowlist, useful for
/// startup logging or admin tooling.
#[cfg(test)]
pub fn allowed_user_ids() -> &'static [i64] {
    ALLOWED_USER_IDS
}

/// Returns the shared group that receives proactive cat alerts.
pub fn alert_chat_ids() -> &'static [i64] {
    ALERT_CHAT_IDS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_users_are_allowed() {
        assert!(is_allowed(222222222));
        assert!(is_allowed(111111111));
    }

    #[test]
    fn unknown_user_is_blocked() {
        assert!(!is_allowed(0));
        assert!(!is_allowed(999_999_999));
        assert!(!is_allowed(-1));
    }

    #[test]
    fn allowlist_is_two_users() {
        assert_eq!(allowed_user_ids().len(), 2);
    }

    #[test]
    fn named_user_ids_match_verified_accounts() {
        assert_eq!(OWNER_USER_ID, 111111111);
        assert_eq!(SECOND_USER_ID, 222222222);
    }

    #[test]
    fn cat_alerts_go_only_to_the_verified_group() {
        assert_eq!(alert_chat_ids(), &[-1_000_000_000]);
    }
}
