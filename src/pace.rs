// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The zero pacer: substituted UL is stream position
// no radio clock paid for, and stream position is time to the gNB's RX, so
// with every UL leg down the zeros go out on a real-time DEADLINE.
//
// - Late is never a debt: the gNB may not pull for seconds (cold `up`, a
//   restart); the deadline re-anchors to now instead of banking that idle
//   time, so no burst follows a pause.
// - One chunk per reply at most (UL_PACE_SPS x UL_PACE_BURST_MS), whatever
//   the gNB asks for.
// - Only while every leg is down: with a live leg, its UE clocks the sum,
//   and metering would halve the survivor.
//   The mixer resets the pacer whenever a leg is up.
// - UL_PACE_SPS = 0 is the negative control: unpaced, free-running.

use std::time::{Duration, Instant};

pub struct ZeroPacer {
    rate: f64,
    chunk: u64,
    due: Option<Instant>,
}

impl ZeroPacer {
    pub fn new(sps: f64, burst_ms: f64) -> Self {
        let chunk = ((sps * burst_ms / 1e3) as u64).max(1);
        ZeroPacer { rate: sps, chunk, due: None }
    }

    /// A leg is up: the next all-down edge re-anchors.
    pub fn reset(&mut self) {
        self.due = None;
    }

    /// `want` zeros asked for at `now`: (how many to hand over, how long to
    /// sleep first). The sleep is at most one chunk, capped at 50 ms so a
    /// clock jump cannot park the mixer.
    pub fn next(&mut self, want: u64, now: Instant) -> (u64, Duration) {
        if self.rate <= 0.0 {
            return (want, Duration::ZERO);
        }
        let mut wait = Duration::ZERO;
        match self.due {
            Some(d) if d > now => wait = (d - now).min(Duration::from_millis(50)),
            _ => self.due = Some(now), // the down edge, or we fell behind
        }
        let n = want.min(self.chunk);
        self.due = self.due.map(|d| d + Duration::from_secs_f64(n as f64 / self.rate));
        (n, wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_on_a_deadline() {
        let mut p = ZeroPacer::new(1e6, 1.0); // 1000-sample chunks, 1 ms each
        let t = Instant::now();
        assert_eq!(p.next(65536, t), (1000, Duration::ZERO));
        assert_eq!(p.next(65536, t), (1000, Duration::from_millis(1)));
        assert_eq!(p.next(400, t).0, 400, "a short ask is served in full");
    }

    #[test]
    fn idle_time_is_not_banked() {
        let mut p = ZeroPacer::new(1e6, 1.0);
        let t = Instant::now();
        p.next(1000, t);
        // the gNB stopped pulling for 5 s: no burst credit, one chunk
        let later = t + Duration::from_secs(5);
        assert_eq!(p.next(65536, later), (1000, Duration::ZERO));
        assert_eq!(p.next(65536, later), (1000, Duration::from_millis(1)));
    }

    #[test]
    fn reset_reanchors_and_zero_rate_is_unpaced() {
        let mut p = ZeroPacer::new(1e6, 1.0);
        let t = Instant::now();
        p.next(1000, t);
        p.next(1000, t);
        p.reset();
        assert_eq!(p.next(1000, t), (1000, Duration::ZERO));
        assert_eq!(ZeroPacer::new(0.0, 1.0).next(65536, t), (65536, Duration::ZERO));
    }
}
