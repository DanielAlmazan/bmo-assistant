//! Night mode: inside the configured window BMO sleeps on screen, and
//! after a while the screen goes dark. A touch, or BMO doing anything,
//! wakes it for a few minutes. A double tap on the face turns the screen
//! off at any hour, until the next touch or until BMO does something.
//! Dark means the HDMI output is really off
//! (see `power`), not just painted black.

use serde_json::Value;

/// How long a touch keeps BMO awake inside the night window.
pub const WAKE_MS: f64 = 3.0 * 60_000.0;

/// The face-related runtime settings (`/api/settings`).
#[derive(Clone, Debug, PartialEq)]
pub struct FaceSettings {
    /// Show subtitles.
    pub subtitles: bool,
    /// Night window as minutes since midnight `(start, end)`; `None` = off.
    pub sleep: Option<(u32, u32)>,
    /// Minutes asleep before the screen goes dark; 0 = never.
    pub screen_off_minutes: u32,
    /// Picture brightness `0.1..=1` (the face dims its own pixels).
    pub brightness: f64,
}

impl Default for FaceSettings {
    fn default() -> Self {
        Self {
            subtitles: true,
            sleep: None,
            screen_off_minutes: 0,
            brightness: 1.0,
        }
    }
}

impl FaceSettings {
    /// Read them from a `GET /api/settings` reply.
    pub fn from_api(reply: &Value) -> Option<Self> {
        let settings = reply.get("settings")?;
        let sleep = settings.get("face_sleep");
        let window = sleep
            .filter(|s| s.get("enabled").and_then(Value::as_bool) == Some(true))
            .and_then(|s| {
                Some((
                    minutes(s.get("start")?.as_str()?)?,
                    minutes(s.get("end")?.as_str()?)?,
                ))
            });
        Some(Self {
            subtitles: settings
                .get("face_subtitles")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            sleep: window,
            screen_off_minutes: settings
                .get("face_screen_off_minutes")
                .and_then(Value::as_u64)
                .map_or(0, |m| m.min(24 * 60) as u32),
            brightness: settings
                .get("face_brightness_percent")
                .and_then(Value::as_f64)
                .map_or(1.0, |p| (p / 100.0).clamp(0.1, 1.0)),
        })
    }

    /// Whether `minute` (since midnight) falls in the night window.
    pub fn is_night(&self, minute: u32) -> bool {
        match self.sleep {
            None => false,
            Some((start, end)) if start < end => start <= minute && minute < end,
            Some((start, end)) => minute >= start || minute < end,
        }
    }
}

fn minutes(hhmm: &str) -> Option<u32> {
    let (h, m) = hhmm.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// What the screen should show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Normal face.
    Awake,
    /// Sleeping face.
    Asleep,
    /// Black screen.
    Dark,
}

/// Tracks when BMO fell asleep and when it was last woken.
#[derive(Debug, Default)]
pub struct Night {
    awake_until: f64,
    asleep_since: Option<f64>,
    /// Turned off by hand (double tap).
    off: bool,
    /// Whether BMO was busy on the last update.
    was_busy: bool,
}

impl Night {
    /// A touch (or BMO talking) keeps it awake for [`WAKE_MS`].
    pub fn poke(&mut self, now: f64) {
        self.awake_until = now + WAKE_MS;
        self.asleep_since = None;
        self.off = false;
    }

    /// Turn the screen off by hand until the next [`Night::poke`].
    pub fn turn_off(&mut self) {
        self.off = true;
        self.awake_until = 0.0;
    }

    /// Decide the screen at `now` (ms) for local `minute` of the day.
    pub fn update(
        &mut self,
        settings: &FaceSettings,
        minute: u32,
        bmo_busy: bool,
        now: f64,
    ) -> Screen {
        // Turned off by hand, only BMO starting something new wakes it:
        // it may still be busy with what it was doing (e.g. listening
        // after the first tap of the double tap).
        let started = bmo_busy && !self.was_busy;
        self.was_busy = bmo_busy;
        if self.off && !started {
            return Screen::Dark;
        }
        if bmo_busy {
            self.poke(now);
        }
        if !settings.is_night(minute) || now < self.awake_until {
            self.asleep_since = None;
            return Screen::Awake;
        }
        let since = *self.asleep_since.get_or_insert(now);
        let off_after = f64::from(settings.screen_off_minutes) * 60_000.0;
        if settings.screen_off_minutes > 0 && now - since >= off_after {
            Screen::Dark
        } else {
            Screen::Asleep
        }
    }

    /// When the screen will next change by itself (going dark), if ever.
    pub fn next_change(&self, settings: &FaceSettings) -> Option<f64> {
        let since = self.asleep_since?;
        (settings.screen_off_minutes > 0)
            .then(|| since + f64::from(settings.screen_off_minutes) * 60_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn night(start: u32, end: u32, off: u32) -> FaceSettings {
        FaceSettings {
            subtitles: true,
            sleep: Some((start, end)),
            screen_off_minutes: off,
            brightness: 1.0,
        }
    }

    #[test]
    fn reads_the_settings_api() {
        let reply: Value = serde_json::from_str(
            r#"{"settings":{"face_subtitles":false,"face_screen_off_minutes":10,"face_brightness_percent":40,
                "face_sleep":{"enabled":true,"start":"23:30","end":"07:30"}}}"#,
        )
        .unwrap_or_default();
        let settings = FaceSettings::from_api(&reply).unwrap_or_default();
        assert!(!settings.subtitles);
        assert_eq!(settings.sleep, Some((23 * 60 + 30, 7 * 60 + 30)));
        assert_eq!(settings.screen_off_minutes, 10);
        assert!((settings.brightness - 0.4).abs() < 1e-9);
        let off: Value = serde_json::from_str(
            r#"{"settings":{"face_sleep":{"enabled":false,"start":"23:30","end":"07:30"}}}"#,
        )
        .unwrap_or_default();
        let off = FaceSettings::from_api(&off).unwrap_or_default();
        assert_eq!(off.sleep, None);
        assert_eq!(off.brightness, 1.0, "old servers: full brightness");
    }

    #[test]
    fn the_window_can_cross_midnight() {
        let s = night(23 * 60 + 30, 7 * 60 + 30, 0);
        assert!(s.is_night(0) && s.is_night(23 * 60 + 45) && s.is_night(7 * 60));
        assert!(!s.is_night(12 * 60) && !s.is_night(7 * 60 + 30));
    }

    #[test]
    fn sleeps_then_goes_dark_and_a_touch_wakes_it() {
        let s = night(0, 24 * 60 - 1, 10);
        let mut n = Night::default();
        assert_eq!(n.update(&s, 60, false, 0.0), Screen::Asleep);
        assert_eq!(n.next_change(&s), Some(600_000.0));
        assert_eq!(n.update(&s, 60, false, 599_000.0), Screen::Asleep);
        assert_eq!(n.update(&s, 60, false, 600_000.0), Screen::Dark);
        n.poke(700_000.0);
        assert_eq!(n.update(&s, 60, false, 700_001.0), Screen::Awake);
        assert_eq!(n.update(&s, 60, false, 700_000.0 + WAKE_MS), Screen::Asleep);
    }

    #[test]
    fn turned_off_by_hand_until_a_touch_or_bmo_talks() {
        let day = FaceSettings::default();
        let mut n = Night::default();
        assert_eq!(n.update(&day, 12 * 60, false, 0.0), Screen::Awake);
        n.turn_off();
        assert_eq!(n.update(&day, 12 * 60, false, 1.0), Screen::Dark);
        assert_eq!(n.update(&day, 12 * 60, false, 3_600_000.0), Screen::Dark);
        n.poke(3_600_001.0);
        assert_eq!(n.update(&day, 12 * 60, false, 3_600_002.0), Screen::Awake);
        // Off while BMO is still busy: stays off until it starts anew.
        assert_eq!(n.update(&day, 12 * 60, true, 3_600_003.0), Screen::Awake);
        n.turn_off();
        assert_eq!(n.update(&day, 12 * 60, true, 3_600_004.0), Screen::Dark);
        assert_eq!(n.update(&day, 12 * 60, false, 3_600_005.0), Screen::Dark);
        assert_eq!(n.update(&day, 12 * 60, true, 3_600_006.0), Screen::Awake);
    }

    #[test]
    fn bmo_talking_keeps_it_awake() {
        let s = night(0, 24 * 60 - 1, 1);
        let mut n = Night::default();
        assert_eq!(n.update(&s, 60, true, 0.0), Screen::Awake);
        assert_eq!(n.update(&s, 60, false, 1_000.0), Screen::Awake);
    }
}
