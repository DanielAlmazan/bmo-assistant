//! System output volume: the PipeWire default sink (the Pi's HDMI
//! speaker, where `pw-play` plays BMO's voice), read and set with `wpctl`.
//!
//! Levels are fractions `0.0..=1.0` as `wpctl` shows them; louder than
//! 100 % is refused because it distorts.

use std::time::Duration;

/// The sink every volume call acts on.
const SINK: &str = "@DEFAULT_AUDIO_SINK@";
/// `wpctl` answers in milliseconds; anything slower means PipeWire is stuck.
const TIMEOUT: Duration = Duration::from_secs(3);

/// Errors reading or setting the volume.
#[derive(Debug, thiserror::Error)]
pub enum VolumeError {
    /// `wpctl` could not be started or did not finish in time.
    #[error("could not run wpctl: {0}")]
    Spawn(String),
    /// `wpctl` ran but failed.
    #[error("wpctl failed: {0}")]
    Failed(String),
    /// `wpctl get-volume` printed something unexpected.
    #[error("unexpected wpctl output: {0:?}")]
    Parse(String),
    /// The requested level is not a number in `0..=1`.
    #[error("volume must be between 0 and 1")]
    OutOfRange,
}

/// Current level of the default sink.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Volume {
    /// Level, `0.0..=1.0`.
    pub volume: f32,
    /// Whether the sink is muted.
    pub muted: bool,
}

/// Parse `wpctl get-volume` output: `Volume: 0.23` or `Volume: 0.23 [MUTED]`.
pub fn parse(output: &str) -> Result<Volume, VolumeError> {
    let rest = output
        .trim()
        .strip_prefix("Volume:")
        .ok_or_else(|| VolumeError::Parse(output.to_string()))?;
    let mut words = rest.split_whitespace();
    let volume = words
        .next()
        .and_then(|w| w.parse::<f32>().ok())
        .ok_or_else(|| VolumeError::Parse(output.to_string()))?;
    let muted = words.any(|w| w == "[MUTED]");
    Ok(Volume { volume, muted })
}

async fn wpctl(args: &[&str]) -> Result<String, VolumeError> {
    let run = tokio::process::Command::new("wpctl")
        .args(args)
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| VolumeError::Spawn("timed out".into()))?
        .map_err(|e| VolumeError::Spawn(e.to_string()))?;
    if !output.status.success() {
        return Err(VolumeError::Failed(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Read the default sink's volume.
pub async fn get() -> Result<Volume, VolumeError> {
    parse(&wpctl(&["get-volume", SINK]).await?)
}

/// Set the default sink's volume to `level` (`0..=1`), unmuting it when
/// the level is above zero; returns the new state.
pub async fn set(level: f32) -> Result<Volume, VolumeError> {
    if !(0.0..=1.0).contains(&level) {
        return Err(VolumeError::OutOfRange);
    }
    wpctl(&["set-volume", SINK, &format!("{level:.2}")]).await?;
    if level > 0.0 {
        wpctl(&["set-mute", SINK, "0"]).await?;
    }
    get().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wpctl_output() {
        assert_eq!(
            parse("Volume: 0.23\n").ok(),
            Some(Volume {
                volume: 0.23,
                muted: false
            })
        );
        assert_eq!(
            parse("Volume: 0.40 [MUTED]").ok(),
            Some(Volume {
                volume: 0.4,
                muted: true
            })
        );
        assert!(parse("Translate: 3").is_err());
        assert!(parse("Volume: loud").is_err());
    }

    #[tokio::test]
    async fn refuses_levels_out_of_range() {
        assert!(matches!(set(1.5).await, Err(VolumeError::OutOfRange)));
        assert!(matches!(set(f32::NAN).await, Err(VolumeError::OutOfRange)));
    }
}
