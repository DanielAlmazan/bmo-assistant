//! Power state of the Pi's HDMI display, read from sysfs.
//!
//! The speaker hangs off the HDMI output: while the face has the screen
//! switched off (night mode or a double tap) the HDMI link is down and
//! anything played is lost. The face wakes the screen when BMO gets busy,
//! so audio that starts on its own (the walkie-talkie) waits here for the
//! link to come back first.

use std::path::Path;
use std::time::Duration;

/// Where the kernel lists display connectors.
const DRM_DIR: &str = "/sys/class/drm";
/// How long to wait for the face to switch the screen back on.
const WAKE_LIMIT: Duration = Duration::from_secs(3);
/// How often the power state is read while waiting.
const POLL: Duration = Duration::from_millis(100);
/// Time a monitor needs to lock onto the signal and pass audio again once
/// the output is powered.
const SETTLE: Duration = Duration::from_millis(1500);

/// Whether the screen is off: some display is plugged in and every plugged
/// one is powered down. `connectors` yields each connector's `status` and
/// `dpms` file contents. No plugged display (headless, or audio through
/// another card) counts as on.
fn all_off<'a>(connectors: impl IntoIterator<Item = (&'a str, &'a str)>) -> bool {
    let mut plugged = connectors
        .into_iter()
        .filter(|(status, _)| status.trim() == "connected")
        .peekable();
    plugged.peek().is_some() && plugged.all(|(_, dpms)| dpms.trim() != "On")
}

/// Reads every connector's `status` and `dpms` under `dir`.
fn read_connectors(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let status = std::fs::read_to_string(path.join("status")).ok()?;
            let dpms = std::fs::read_to_string(path.join("dpms")).ok()?;
            Some((status, dpms))
        })
        .collect()
}

/// Whether the HDMI display is switched off right now.
pub fn is_off() -> bool {
    let connectors = read_connectors(Path::new(DRM_DIR));
    all_off(connectors.iter().map(|(status, dpms)| (status.as_str(), dpms.as_str())))
}

/// Waits until the display is back on and can carry sound. Call it after
/// giving the face a reason to wake the screen. Returns `false` if the
/// screen stayed off (no face running, for instance).
pub async fn wait_until_audible() -> bool {
    let deadline = tokio::time::Instant::now() + WAKE_LIMIT;
    while is_off() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(POLL).await;
    }
    tokio::time::sleep(SETTLE).await;
    true
}

#[cfg(test)]
mod tests {
    use super::all_off;

    #[test]
    fn off_only_when_every_plugged_display_is_off() {
        assert!(all_off([("connected\n", "Off\n"), ("disconnected\n", "On\n")]));
        assert!(!all_off([("connected\n", "On\n"), ("disconnected\n", "Off\n")]));
        assert!(!all_off([("connected\n", "Off\n"), ("connected\n", "On\n")]));
    }

    #[test]
    fn no_plugged_display_counts_as_on() {
        assert!(!all_off([("disconnected\n", "Off\n"), ("unknown\n", "Off\n")]));
        assert!(!all_off([]));
    }
}
