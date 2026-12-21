// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0

//! BROKER_PROBE=1: per-UE latency histograms, read once a second by the UL
//! mixer's probe. Off, every record is one relaxed load and a branch.
//!
//! Per leg i:
//!   ul      UL request sent to the UE -> its reply received (UE turnaround)
//!   dlgap   DL reply sent to the UE   -> its next DL request
//!   dlwait  DL request received       -> the ring has samples for it
//! Bins are BIN_US wide up to NBINS * BIN_US; the last bin is "longer".

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

pub const BIN_US: u64 = 50;
pub const NBINS: usize = 201;

pub struct Hist {
    bins: Vec<AtomicU64>,
    sum_us: AtomicU64,
}

impl Hist {
    fn new() -> Self {
        Hist { bins: (0..NBINS).map(|_| AtomicU64::new(0)).collect(), sum_us: AtomicU64::new(0) }
    }
    pub fn add(&self, d: Duration) {
        let us = d.as_micros() as u64;
        let b = ((us / BIN_US) as usize).min(NBINS - 1);
        self.bins[b].fetch_add(1, Ordering::Relaxed);
        self.sum_us.fetch_add(us, Ordering::Relaxed);
    }
    /// Takes the counts and zeroes them: (count, total µs, p50 µs, p95 µs).
    /// A percentile is its bin's upper edge.
    pub fn take(&self) -> (u64, u64, u64, u64) {
        let c: Vec<u64> = self.bins.iter().map(|b| b.swap(0, Ordering::Relaxed)).collect();
        let sum = self.sum_us.swap(0, Ordering::Relaxed);
        let n: u64 = c.iter().sum();
        (n, sum, pct(&c, n, 0.50), pct(&c, n, 0.95))
    }
}

fn pct(c: &[u64], n: u64, p: f64) -> u64 {
    if n == 0 {
        return 0;
    }
    let want = (p * n as f64).ceil().max(1.0) as u64;
    let mut acc = 0;
    for (i, k) in c.iter().enumerate() {
        acc += k;
        if acc >= want {
            return (i as u64 + 1) * BIN_US;
        }
    }
    NBINS as u64 * BIN_US
}

pub struct Leg {
    pub ul: Hist,
    pub dlgap: Hist,
    pub dlwait: Hist,
}

static ON: AtomicBool = AtomicBool::new(false);
static LEGS: OnceLock<Vec<Leg>> = OnceLock::new();

/// Called once from main, before the legs start.
pub fn init(n: usize) {
    let on = std::env::var("BROKER_PROBE").map_or(false, |v| v == "1");
    let _ = LEGS.set((0..n).map(|_| Leg { ul: Hist::new(), dlgap: Hist::new(), dlwait: Hist::new() }).collect());
    ON.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Leg i's histograms, when the probe is on.
pub fn leg(i: usize) -> Option<&'static Leg> {
    if !on() {
        return None;
    }
    LEGS.get().and_then(|l| l.get(i))
}

/// One line per leg, the histograms zeroed.
pub fn report() -> Vec<String> {
    let Some(legs) = LEGS.get() else { return vec![] };
    legs.iter()
        .enumerate()
        .map(|(i, l)| {
            let f = |h: &Hist, name: &str| {
                let (n, sum, p50, p95) = h.take();
                format!("{name} {n} x p50 {p50} p95 {p95} sum {} ms", sum / 1000)
            };
            format!("probe ue{}: {}, {}, {}", i + 1, f(&l.ul, "ul"), f(&l.dlgap, "dlgap"), f(&l.dlwait, "dlwait"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_bin_upper_edges() {
        let h = Hist::new();
        for us in [10, 60, 60, 60, 120, 900] {
            h.add(Duration::from_micros(us));
        }
        h.add(Duration::from_secs(1)); // past the last bin: "longer"
        let (n, sum, p50, p95) = h.take();
        assert_eq!((n, sum), (7, 10 + 180 + 120 + 900 + 1_000_000));
        assert_eq!(p50, 100); // 4th of 7 is in [50, 100)
        assert_eq!(p95, NBINS as u64 * BIN_US);
        assert_eq!(h.take(), (0, 0, 0, 0), "take zeroes");
    }
}
