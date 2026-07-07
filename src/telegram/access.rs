//! Allow-list enforcement for the Telegram bot. Pure logic, no I/O.
//!
//! Adding/removing a user is a one-line change here.

/// Hard-coded list of allowed Telegram user IDs. Anyone outside this
/// list gets the "Acceso denegado" reply.
const ALLOWED_USER_IDS: &[i64] = &[
    222222222, // owner
    111111111, // second user
];

/// Returns `true` if `user_id` is on the bot's allowlist.
pub fn is_allowed(user_id: i64) -> bool {
    ALLOWED_USER_IDS.contains(&user_id)
}

/// Returns a static reference to the current allowlist, useful for
/// startup logging or admin tooling.
pub fn allowed_user_ids() -> &'static [i64] {
    ALLOWED_USER_IDS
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
}
