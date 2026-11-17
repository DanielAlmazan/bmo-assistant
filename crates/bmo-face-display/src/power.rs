//! Turning the display really off at night.
//!
//! The HDMI panel has no backlight control, but the compositor (labwc)
//! can stop driving the output through the wlr output power management
//! protocol, and the panel goes dark. `wlopm` does exactly that; it runs
//! on a worker thread so a slow compositor never stalls a frame, and
//! orders are applied in sequence so a quick off/on cannot arrive
//! reversed. Touch still reaches the window while the output is off, so
//! a tap turns it back on.

use std::process::Command;
use std::sync::mpsc;

/// Default `wlopm` binary.
pub const DEFAULT_WLOPM: &str = "/usr/bin/wlopm";

/// Switches the display on and off, remembering what it last asked for.
#[derive(Debug)]
pub struct Power {
    orders: Option<mpsc::Sender<bool>>,
    on: Option<bool>,
    wlopm: String,
    output: String,
}

impl Power {
    /// Start the worker. `output` is the `wlopm` output name (`*` = all).
    pub fn spawn(wlopm: String, output: String) -> Self {
        let (tx, rx) = mpsc::channel::<bool>();
        let (bin, out) = (wlopm.clone(), output.clone());
        let worker = std::thread::Builder::new()
            .name("display-power".into())
            .spawn(move || {
                for on in rx {
                    run(&bin, &out, on);
                }
            });
        let orders = match worker {
            Ok(_) => Some(tx),
            Err(error) => {
                tracing::warn!(%error, "no display power thread; the screen will only go black");
                None
            }
        };
        Self {
            orders,
            on: None,
            wlopm,
            output,
        }
    }

    /// Ask for the display on or off; repeated requests do nothing.
    pub fn set(&mut self, on: bool) {
        if self.on == Some(on) {
            return;
        }
        self.on = Some(on);
        if let Some(orders) = &self.orders
            && orders.send(on).is_err()
        {
            tracing::warn!("the display power thread is gone");
            self.orders = None;
        }
    }
}

impl Drop for Power {
    /// Never leave the screen off on a clean exit («Ir al escritorio»).
    /// A kill skips this; the next start turns it on again.
    fn drop(&mut self) {
        if self.on == Some(false) {
            run(&self.wlopm, &self.output, true);
        }
    }
}

fn run(wlopm: &str, output: &str, on: bool) {
    let flag = if on { "--on" } else { "--off" };
    match Command::new(wlopm).arg(flag).arg(output).output() {
        // wlopm 0.1 exits 0 even when it fails, so stderr is the signal.
        Ok(done) if done.status.success() && done.stderr.is_empty() => {
            tracing::info!(on, "display power");
        }
        Ok(done) => tracing::warn!(
            on,
            status = %done.status,
            stderr = %String::from_utf8_lossy(&done.stderr).trim(),
            "wlopm failed; the screen is only painted black"
        ),
        Err(error) => tracing::warn!(%error, wlopm, "could not run wlopm"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_orders_are_dropped() {
        // A binary that does not exist: run() only logs.
        let mut power = Power::spawn("/nonexistent/wlopm".into(), "*".into());
        power.set(true);
        assert_eq!(power.on, Some(true));
        power.set(true);
        power.set(false);
        assert_eq!(power.on, Some(false));
    }
}
