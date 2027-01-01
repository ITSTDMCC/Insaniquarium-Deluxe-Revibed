//! (Port addition) The player's display choices in the Options dialog, HD or standard art, and
//! 60 or 120 frames a second. Both are kept in the saved registry.

use crate::sexy::app_host::{registry_read_boolean, registry_read_integer, registry_write};
use crate::sexy::prelude::*;
use bevy::prelude::*;
use std::time::{Duration, Instant};

const HD_KEY: &str = "PortHd";
const RATE_KEY: &str = "PortFrameRate";

/// There is HD art to switch to.
pub fn has_art(g: &G) -> bool {
    g.vfs.root.join("hd").is_dir()
}

/// The saved choice of art, right after the registry is read. (`--hd` wins over it.)
pub fn restore_art(g: &mut G) {
    if !g.hd.enabled
        && let Some(on) = registry_read_boolean(g, HD_KEY)
    {
        g.hd.enabled = on;
    }
}

/// Switches the art and saves the choice.
pub fn set_art(g: &mut G, hd: bool) {
    g.hd.enabled = hd;
    registry_write(g, HD_KEY, (hd as i32).to_string());
}

/// The frame rate: 60 or 120. Until the player chooses, the game runs at the monitor's own
/// rate (shown as 120).
pub fn rate(g: &mut G) -> i32 {
    registry_read_integer(g, RATE_KEY).unwrap_or(120)
}

pub fn set_rate(g: &mut G, rate: i32) {
    registry_write(g, RATE_KEY, rate.to_string());
}

/// The rate to hold: the chosen one, when the monitor (in thousandths of a hertz) is
/// clearly faster.
fn rate_to_hold(rate: Option<i32>, refresh: Option<u32>) -> Option<i32> {
    rate.filter(|&r| r > 0 && refresh.is_some_and(|hz| hz as f64 > r as f64 * 1050.0))
}

/// Spaces the frames evenly at the chosen rate when the monitor is faster. Otherwise vsync sets
/// the pace.
pub fn pace(mut g: ResMut<G>, windows: Query<&bevy::window::OnMonitor>, monitors: Query<&bevy::window::Monitor>, mut next: Local<Option<Instant>>) {
    // (Scripted runs go as fast as they can.)
    let scripted = std::env::var_os("WINFISH_FIXED_STEPS").is_some();
    let rate = registry_read_integer(&mut g, RATE_KEY);
    let refresh = windows.iter().next().and_then(|w| monitors.get(w.0).ok()).and_then(|m| m.refresh_rate_millihertz);
    let hold = rate_to_hold(rate, refresh);
    let Some(rate) = hold.filter(|_| !scripted) else {
        *next = None;
        return;
    };
    let now = Instant::now();
    let interval = Duration::from_secs_f64(1.0 / rate as f64);
    let due = next.map_or(now, |n| n.max(now - interval));
    if due > now {
        std::thread::sleep(due - now);
    }
    *next = Some(due + interval);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_only_below_the_monitor() {
        assert_eq!(rate_to_hold(None, Some(144_000)), None);
        assert_eq!(rate_to_hold(Some(60), Some(144_000)), Some(60));
        assert_eq!(rate_to_hold(Some(120), Some(144_000)), Some(120));
        assert_eq!(rate_to_hold(Some(120), Some(119_880)), None);
        assert_eq!(rate_to_hold(Some(60), Some(59_940)), None);
        assert_eq!(rate_to_hold(Some(120), Some(60_000)), None);
        assert_eq!(rate_to_hold(Some(60), None), None);
    }

    #[test]
    fn choices_are_kept() {
        let mut g = G::default();
        assert_eq!(rate(&mut g), 120);
        set_rate(&mut g, 60);
        set_art(&mut g, true);
        assert_eq!(rate(&mut g), 60);
        g.hd.enabled = false;
        restore_art(&mut g);
        assert!(g.hd.enabled);
        set_art(&mut g, false);
        // `--hd` wins over the saved choice.
        g.hd.enabled = true;
        restore_art(&mut g);
        assert!(g.hd.enabled);
    }
}
