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
//! Retained CPU buffer pool for PZDCguard.
//!
//! Freed pixel buffers keep their capacity inside a bounded free-list and are
//! handed back to the next allocation instead of being returned to the OS.

use std::sync::{Mutex, OnceLock};

/// Total retained CPU buffer capacity kept for reuse (internal PZDCguard limit).
pub const RAM_RETAIN_BYTES: usize = 32 * 1024 * 1024;
/// Estimated VRAM budget for optional GPU texture caches (internal PZDCguard limit).
pub const VRAM_CACHE_BYTES: usize = 128 * 1024 * 1024;

struct BufferPool {
    max_bytes: usize,
    retained: usize,
    free: Vec<Vec<u8>>,
}

impl BufferPool {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            retained: 0,
            free: Vec::new(),
        }
    }

    fn take(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut best: Option<usize> = None;
        for (i, block) in self.free.iter().enumerate() {
            if block.capacity() < len {
                continue;
            }
            if best.is_none_or(|b| block.capacity() < self.free[b].capacity()) {
                best = Some(i);
            }
        }
        if let Some(i) = best {
            let mut block = self.free.swap_remove(i);
            self.retained = self.retained.saturating_sub(block.capacity());
            block.clear();
            return Some(block);
        }
        let mut block = Vec::new();
        if block.try_reserve_exact(len).is_err() {
            crate::pzdc_guard::request_pzdc_guard();
            return None;
        }
        Some(block)
    }

    fn give(&mut self, mut block: Vec<u8>) {
        let cap = block.capacity();
        if cap == 0 || self.retained.saturating_add(cap) > self.max_bytes {
            return;
        }
        block.clear();
        self.retained += cap;
        self.free.push(block);
    }

    fn retained(&self) -> usize {
        self.retained
    }
}

static GLOBAL_POOL: OnceLock<Mutex<BufferPool>> = OnceLock::new();

fn pool() -> &'static Mutex<BufferPool> {
    GLOBAL_POOL.get_or_init(|| Mutex::new(BufferPool::new(RAM_RETAIN_BYTES)))
}

/// Take a reusable buffer with capacity for at least `len` bytes.
/// Returns `None` and requests PZDCguard if the allocation fails.
pub fn take_buffer(len: usize) -> Option<Vec<u8>> {
    let mut guard = pool().lock().unwrap_or_else(|err| err.into_inner());
    guard.take(len)
}

/// Return a CPU buffer to the retained pool (or drop it when over the cap).
pub fn return_buffer(block: Vec<u8>) {
    let mut guard = pool().lock().unwrap_or_else(|err| err.into_inner());
    guard.give(block);
}

/// Total retained CPU buffer bytes currently kept in the free-list.
pub fn retained_bytes() -> usize {
    let guard = pool().lock().unwrap_or_else(|err| err.into_inner());
    guard.retained()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_pool_reuses_buffer_and_respects_retention_cap() {
        let mut pool = BufferPool::new(4096);
        let first = pool.take(1024).expect("first allocation");
        assert!(first.capacity() >= 1024);
        assert_eq!(pool.retained(), 0);
        let ptr = first.as_ptr();
        pool.give(first);
        assert_eq!(pool.retained(), 1024);
        let second = pool.take(512).expect("reuse");
        assert_eq!(second.as_ptr(), ptr);
        assert_eq!(pool.retained(), 0);
        pool.give(second);
        assert_eq!(pool.retained(), 1024);

        let too_big = pool.take(8192).expect("fallback allocation");
        pool.give(too_big);
        assert_eq!(pool.retained(), 1024, "blocks over the cap are not retained");
    }

    #[test]
    fn global_pool_round_trips_retained_capacity() {
        let mut buf = take_buffer(128).expect("buffer");
        buf.extend_from_slice(&[1, 2, 3, 4]);
        let cap = buf.capacity();
        return_buffer(buf);
        let reused = take_buffer(64).expect("reused buffer");
        assert!(reused.capacity() >= cap);
        assert!(reused.is_empty());
    }
}
