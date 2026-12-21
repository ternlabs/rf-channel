// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The rejoin rate log: once a leg comes UP, every leg's rates once a second
// for REJOIN_RATE_LOG_S, kept open while the chain crawls. A contract
// (docs/CONTRACT.md, section 3): scripts read the `rate ueN:` lines.
//
// Legs start up (with a start grace), so the start logs no UP: the
// window opens on a leg's first UP after a DOWN. WAIT_LOG prints nothing.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Nanoseconds since the first call: the clock in the atomics below.
pub fn now_ns() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// Per-UE state and counters, shared by the socket threads, the rate log
/// and the control socket.
pub struct LegStats {
    /// UL samples of this UE the mixer consumed
    pub ul_pos: AtomicU64,
    /// UL samples received from the UE
    pub ue_rx: AtomicU64,
    /// zeros the mixer put in this UE's place while its UL leg was down
    pub ul_subst: AtomicU64,
    /// DL samples delivered to the UE
    pub dl_served: AtomicU64,
    pub ul_up: AtomicBool,
    pub dl_up: AtomicBool,
    /// times each leg went down, [UL, DL] (for the watcher: a poll of the
    /// up flags can miss a short down)
    pub downs: [AtomicU64; 2],
    /// now_ns() of the UL leg's last reply; peers push it forward (grace)
    pub ul_last: AtomicU64,
    /// the UE's departures: left, and per leg [UL, DL]
    pub link: Mutex<(u64, [u64; 2])>,
    /// The splice anchor, written by the
    /// DL leg: (leave count, forget count, stream position of the UE
    /// process's local time 0). None until the DL leg serves the process.
    pub epoch: Mutex<Option<(u64, u64, i64)>>,
    /// UL leg -> DL leg: the UE's clock was given up this many times;
    /// the DL leg restarts its count on a change.
    pub forget_req: AtomicU64,
    /// UE samples dropped / zeros padded by the splice (cumulative)
    pub ul_dropped: AtomicU64,
    pub ul_padded: AtomicU64,
}

impl LegStats {
    fn new() -> Self {
        LegStats {
            ul_pos: AtomicU64::new(0),
            ue_rx: AtomicU64::new(0),
            ul_subst: AtomicU64::new(0),
            dl_served: AtomicU64::new(0),
            ul_up: AtomicBool::new(true),
            dl_up: AtomicBool::new(true),
            downs: [AtomicU64::new(0), AtomicU64::new(0)],
            ul_last: AtomicU64::new(now_ns()),
            link: Mutex::new((0, [0, 0])),
            epoch: Mutex::new(None),
            forget_req: AtomicU64::new(0),
            ul_dropped: AtomicU64::new(0),
            ul_padded: AtomicU64::new(0),
        }
    }

    /// How many of this UE's processes have left (UeLink.left).
    pub fn left(&self) -> u64 {
        self.link.lock().unwrap().0
    }

    /// Leg `leg` (0 UL, 1 DL) saw its last TCP peer close (UeLink.leave):
    /// the n-th departure on one leg is the n-th on the other, so `left`
    /// is the larger count and one process counts once.
    pub fn leave(&self, label: &str, leg: usize) {
        let name = ["UL", "DL"][leg];
        let first = {
            let mut l = self.link.lock().unwrap();
            l.1[leg] += 1;
            let first = l.1[leg] > l.0;
            if first {
                l.0 = l.1[leg];
            }
            first
        };
        if first {
            println!("{label} left: TCP close on its {name} leg \u{2014} both legs down");
        } else {
            println!("{label} {name} leg: TCP close of a process already counted gone");
        }
    }
}

pub struct RateLog {
    pub legs: Vec<LegStats>,
    /// samples the UL mixer has sent to the gNB (get_clock's ul_samples)
    pub ul_sent: AtomicU64,
    window: f64,
    slow_sps: f64,
    until: Mutex<Option<Instant>>,
    cv: Condvar,
}

impl RateLog {
    pub fn new(n: usize, window: f64, slow_sps: f64) -> Self {
        RateLog {
            legs: (0..n).map(|_| LegStats::new()).collect(),
            ul_sent: AtomicU64::new(0),
            window,
            slow_sps,
            until: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    fn open(until: &Option<Instant>) -> bool {
        until.map_or(false, |u| Instant::now() < u)
    }

    pub fn poke(&self, why: &str) {
        if self.window <= 0.0 {
            return;
        }
        let mut u = self.until.lock().unwrap();
        if !Self::open(&u) {
            println!(
                "rate log: {why} UP \u{2014} every leg's rate, 1/s for {} s",
                crate::pyfmt::g(self.window)
            );
        }
        *u = Some(Instant::now() + Duration::from_secs_f64(self.window));
        self.cv.notify_all();
    }

    fn sample(&self) -> Vec<[u64; 4]> {
        self.legs
            .iter()
            .map(|l| {
                [
                    l.ul_pos.load(Ordering::Relaxed),
                    l.ue_rx.load(Ordering::Relaxed),
                    l.ul_subst.load(Ordering::Relaxed),
                    l.dl_served.load(Ordering::Relaxed),
                ]
            })
            .collect()
    }

    pub fn run(&self) {
        let mut crawl_since: Option<Instant> = None;
        loop {
            {
                let mut u = self.until.lock().unwrap();
                while !Self::open(&u) {
                    if crate::stopping() {
                        return;
                    }
                    u = self.cv.wait_timeout(u, Duration::from_millis(100)).unwrap().0;
                }
            }
            let (t0, prev) = (Instant::now(), self.sample());
            std::thread::sleep(Duration::from_secs(1));
            let (dt, cur) = (t0.elapsed().as_secs_f64(), self.sample());
            let mut out = String::new();
            let mut chain = 0f64;
            for (i, (a, b)) in prev.iter().zip(&cur).enumerate() {
                let r = |k: usize| (b[k] - a[k]) as f64 / dt / 1e6;
                let (ul, ue, sub, dl) = (r(0), r(1), r(2), r(3));
                chain = chain.max(ul);
                let ud = |b: &AtomicBool| if b.load(Ordering::Relaxed) { "up" } else { "down" };
                let l = &self.legs[i];
                out += &format!(
                    "rate ue{}: UL {ul:.2} (UE {ue:.2}, subst {sub:.2}) DL {dl:.2} MS/s, UL {} DL {}\n",
                    i + 1,
                    ud(&l.ul_up),
                    ud(&l.dl_up)
                );
            }
            if chain * 1e6 < self.slow_sps {
                crawl_since.get_or_insert(t0);
                let mut u = self.until.lock().unwrap();
                let keep = Instant::now() + Duration::from_millis(1500);
                *u = Some(u.map_or(keep, |x| x.max(keep)));
            } else if let Some(s) = crawl_since.take() {
                out += &format!(
                    "rate log: crawl over after {:.0} s (chain below {:.2} MS/s)\n",
                    t0.duration_since(s).as_secs_f64(),
                    self.slow_sps / 1e6
                );
            }
            use std::io::Write;
            let mut so = std::io::stdout().lock(); // one write, never interleaved
            let _ = so.write_all(out.as_bytes());
            let _ = so.flush();
        }
    }
}
