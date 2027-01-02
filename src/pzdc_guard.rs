// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 BlucherSKK <rus.bondarenko2007@gmail.com>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
//! PZDCguard: graceful degraded mode on allocation pressure.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const DEFAULT_RETRY_MS: u64 = 2000;
pub const MIN_RETRY_MS: u64 = 100;
pub const MAX_RETRY_MS: u64 = 3_600_000;
pub const PZDC_NOTIFICATION: &str = "PZDCguard activated: CHECK RAM|VRAM";
pub const PZDC_TEXTURE_PNG: &[u8] = include_bytes!("../data/pzdc-guard.png");

/// Minimum available system memory before leaving degraded mode (internal).
pub const RECOVERY_MIN_AVAILABLE_BYTES: u64 = 256 * 1024 * 1024;

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Request entering PZDCguard on the next compositor tick (called from fallible allocations).
pub fn request_pzdc_guard() {
    REQUESTED.store(true, Ordering::Release);
}

/// Consume a pending automatic PZDCguard request.
pub fn take_pzdc_guard_request() -> bool {
    REQUESTED.swap(false, Ordering::AcqRel)
}

pub fn has_pzdc_guard_request() -> bool {
    REQUESTED.load(Ordering::Acquire)
}

#[derive(Debug, Clone)]
pub struct BakedPzdcTexture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Embedded 64x64 "CHECK RAM|VRAM" tile texture, decoded once.
pub fn baked_texture() -> Option<&'static BakedPzdcTexture> {
    static CELL: OnceLock<Option<BakedPzdcTexture>> = OnceLock::new();
    CELL.get_or_init(|| {
        let (width, height, mut pixels) = crate::icons::decode_png_rgba(PZDC_TEXTURE_PNG)?;
        if width == 0 || height == 0 || pixels.len() != (width as usize * height as usize * 4) {
            return None;
        }
        // Dockapps expect premultiplied RGBA. The bundled tile is opaque, but
        // normalize any transparent pixels too.
        for px in pixels.chunks_exact_mut(4) {
            let a = px[3] as u16;
            if a != 255 {
                px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
                px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
                px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
            }
        }
        Some(BakedPzdcTexture {
            width,
            height,
            pixels,
        })
    })
    .as_ref()
}

pub fn retry_duration(ms: u64) -> Duration {
    Duration::from_millis(ms.clamp(MIN_RETRY_MS, MAX_RETRY_MS))
}

#[derive(Debug, Default)]
pub struct PzdcGuardState {
    pub active: bool,
    pub forced: bool,
    next_retry_at: Option<Instant>,
    pub activations: u64,
}

impl PzdcGuardState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Activate degraded mode. Returns true when this transitioned into PZDCguard.
    pub fn activate(&mut self, now: Instant, retry_ms: u64, forced: bool) -> bool {
        if self.active {
            self.forced |= forced;
            if forced {
                self.next_retry_at = None;
            }
            return false;
        }
        self.active = true;
        self.forced = forced;
        self.activations = self.activations.saturating_add(1);
        self.next_retry_at = (!forced).then(|| now + retry_duration(retry_ms));
        true
    }

    /// Leave degraded mode. Returns true when this transitioned out of PZDCguard.
    pub fn deactivate(&mut self) -> bool {
        let was_active = self.active;
        self.active = false;
        self.forced = false;
        self.next_retry_at = None;
        was_active
    }

    pub fn retry_due(&self, now: Instant) -> bool {
        self.active && !self.forced && self.next_retry_at.is_some_and(|at| now >= at)
    }

    pub fn schedule_retry(&mut self, now: Instant, retry_ms: u64) {
        if self.active && !self.forced {
            self.next_retry_at = Some(now + retry_duration(retry_ms));
        }
    }

    pub fn next_retry_at(&self) -> Option<Instant> {
        self.next_retry_at
    }
}

pub fn parse_mem_available_kb(meminfo: &str) -> Option<u64> {
    for line in meminfo.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("MemAvailable:") {
            return parts.next()?.parse::<u64>().ok();
        }
    }
    None
}

pub fn system_memory_available_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_mem_available_kb(&text).map(|kb| kb.saturating_mul(1024))
}

pub fn recovery_allowed(available_bytes: Option<u64>, probe_ok: bool) -> bool {
    probe_ok && available_bytes.is_none_or(|avail| avail >= RECOVERY_MIN_AVAILABLE_BYTES)
}

fn probe_allocation() -> bool {
    let mut probe: Vec<u8> = Vec::new();
    probe.try_reserve_exact(64 * 1024).is_ok()
}

/// True when enough memory is available and a small fallible probe succeeds.
pub fn recovery_ready() -> bool {
    recovery_allowed(system_memory_available_bytes(), probe_allocation())
}

/// Signal used by `gefach --debug=pzdc` / `--debug=nopzdc`.
pub fn debug_control_signal(value: &str) -> Option<i32> {
    match value.trim().to_ascii_lowercase().as_str() {
        "pzdc" => Some(libc::SIGUSR1),
        "nopzdc" => Some(libc::SIGUSR2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_activation_forced_hold_and_retry_schedule() {
        let t0 = Instant::now();
        let mut state = PzdcGuardState::new();
        assert!(!state.active);
        assert!(state.activate(t0, 2000, false));
        assert_eq!(state.activations, 1);
        assert!(state.active && !state.forced);
        assert!(!state.activate(t0, 2000, false), "already active");
        assert_eq!(state.activations, 1);
        assert!(!state.retry_due(t0 + Duration::from_millis(1999)));
        assert!(state.retry_due(t0 + Duration::from_millis(2000)));
        state.schedule_retry(t0 + Duration::from_millis(2000), 2000);
        assert!(!state.retry_due(t0 + Duration::from_millis(3999)));
        assert!(state.retry_due(t0 + Duration::from_millis(4000)));

        let mut forced = PzdcGuardState::new();
        assert!(forced.activate(t0, 2000, true));
        assert!(forced.forced);
        assert!(forced.next_retry_at().is_none());
        assert!(!forced.retry_due(t0 + Duration::from_secs(3600)));
        assert!(forced.deactivate());
        assert!(!forced.active && !forced.forced);
        assert!(!forced.deactivate(), "already inactive");
    }

    #[test]
    fn recovery_requires_probe_and_enough_available_memory() {
        assert!(recovery_allowed(None, true));
        assert!(!recovery_allowed(None, false));
        assert!(recovery_allowed(Some(RECOVERY_MIN_AVAILABLE_BYTES), true));
        assert!(!recovery_allowed(Some(RECOVERY_MIN_AVAILABLE_BYTES - 1), true));
        assert_eq!(parse_mem_available_kb("MemTotal: 100 kB\nMemAvailable: 1234 kB\n"), Some(1234));
        assert_eq!(parse_mem_available_kb("MemTotal: 100 kB\n"), None);
    }

    #[test]
    fn bundled_check_texture_is_present_and_valid() {
        let tex = baked_texture().expect("bundled PZDCguard texture");
        assert_eq!((tex.width, tex.height), (64, 64));
        assert_eq!(tex.pixels.len(), 64 * 64 * 4);
        assert!(tex.pixels.chunks_exact(4).any(|px| px[0] > 150 && px[1] > 150));
    }

    #[test]
    fn debug_control_values_map_to_signals() {
        assert_eq!(debug_control_signal("pzdc"), Some(libc::SIGUSR1));
        assert_eq!(debug_control_signal("NOPZDC"), Some(libc::SIGUSR2));
        assert_eq!(debug_control_signal("other"), None);
    }
}
