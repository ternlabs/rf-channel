// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// Fast fading on the stream's own time: each leg's samples are multiplied by
// a complex factor that follows the published Clarke / Jakes model, a sum of
// plane waves arriving from all round a moving receiver.
//
// - The pattern is a function of the distance travelled, in wavelengths (the
//   running sum of Doppler x time). Slower is the same pattern, stretched;
//   Doppler 0 keeps the fade it has.
// - It is worked out at every multiple of GRID samples, with straight lines
//   between. Commands take effect on that grid too. So the factor at a
//   sample depends on its position and the commands only, never on reply
//   sizes, arrival times or the clock's speed.
// - Late commands are refused on every leg they name, and a claim can be
//   repeated with the same result, as for gains (gains.rs).
// - Sine and cosine come from the libm crate, not the system's library,
//   which may round differently on another machine.
// - A leg with no fading gets None, and takes the path it had without this.

use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::sync::Mutex;

/// Samples between two computed points (22 us at 11.52 MS/s).
pub const GRID: u64 = 256;
/// Above this the straight lines between points stop being close.
pub const MAX_DOPPLER_HZ: f64 = 500.0;
pub const MAX_K_DB: f64 = 100.0;
const WAVES: usize = 32;
/// Commands waiting per leg, as for gains.
const MAX_PENDING: usize = 4096;

/// Leg numbers for noise::seed: apart from the noise's own (0.. and 99).
pub const DL_LEG: u64 = 100;
pub const UL_LEG: u64 = 200;

/// One leg's setting in a command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub doppler_hz: f64,
    /// Power of the direct path over the reflections'; None: no direct path.
    pub k_db: Option<f64>,
}

/// A stretch of constant motion, from a grid position on.
#[derive(Clone, Copy, Debug)]
struct Stretch {
    at: u64,
    dist: f64, // wavelengths travelled at `at`
    motion: Motion,
}

impl Stretch {
    fn dist_at(&self, p: u64, srate: f64) -> f64 {
        self.dist + self.motion.doppler_hz * (p.saturating_sub(self.at) as f64 / srate)
    }
}

/// What follows `now` when `m` comes into force at `at`.
fn follow(now: Option<Stretch>, at: u64, m: Option<Motion>, srate: f64) -> Option<Stretch> {
    let dist = now.map_or(0.0, |s| s.dist_at(at, srate)); // off before: the pattern's beginning
    m.map(|motion| Stretch { at, dist, motion })
}

#[derive(Default)]
struct Track {
    now: Option<Stretch>,
    claimed: u64,
    next: VecDeque<(u64, Option<Motion>)>, // by position, all on the grid
}

impl Track {
    fn settle(&mut self, at: u64, srate: f64) {
        while let Some(&(p, m)) = self.next.front() {
            if p > at {
                break;
            }
            self.now = follow(self.now, p, m, srate);
            self.next.pop_front();
        }
    }

    /// The stretches that cover `n` samples from `at`, each with the first
    /// position it holds for. None: no fading anywhere in them.
    fn claim(&mut self, at: u64, n: usize, srate: f64) -> Option<Vec<(u64, Option<Stretch>)>> {
        self.settle(at, srate);
        let end = at + n as u64;
        self.claimed = self.claimed.max(end);
        let mut out = vec![(at, self.now)];
        for &(p, m) in self.next.iter().take_while(|(p, _)| *p < end) {
            let now = out[out.len() - 1].1;
            out.push((p, follow(now, p, m, srate)));
        }
        out.iter().any(|(_, s)| s.is_some()).then_some(out)
    }
}

struct Tracks {
    dl: Vec<Track>,
    ul: Vec<Track>,
}

pub struct Fading {
    srate: f64,
    seed_base: u64,
    tracks: Mutex<Tracks>,
}

impl Fading {
    pub fn new(n: usize, srate: f64, seed_base: u64) -> Self {
        let t = || (0..n).map(|_| Track::default()).collect();
        Fading { srate, seed_base, tracks: Mutex::new(Tracks { dl: t(), ul: t() }) }
    }

    /// The pattern of one leg, for the thread that serves it.
    pub fn dl_pattern(&self, i: usize) -> Pattern {
        Pattern::new(crate::noise::seed(self.seed_base, DL_LEG + i as u64), self.srate)
    }
    pub fn ul_pattern(&self, i: usize) -> Pattern {
        Pattern::new(crate::noise::seed(self.seed_base, UL_LEG + i as u64), self.srate)
    }

    /// DL leg `i` is about to hand out `n` samples from `at`.
    pub fn claim_dl(&self, i: usize, at: u64, n: usize, pattern: &mut Pattern) -> Option<Curve> {
        let s = self.tracks.lock().unwrap().dl[i].claim(at, n, self.srate)?;
        Some(pattern.curve(at, n, &s)) // worked out with the lock released
    }

    /// DL leg `i` is down and dragged along to `at`.
    pub fn skip_dl(&self, i: usize, at: u64) {
        self.tracks.lock().unwrap().dl[i].settle(at, self.srate);
    }

    /// The mixer is about to hand out `n` samples of the sum from `at`: a
    /// curve per leg.
    pub fn claim_ul(&self, at: u64, n: usize, patterns: &mut [Pattern]) -> Vec<Option<Curve>> {
        let legs: Vec<_> =
            self.tracks.lock().unwrap().ul.iter_mut().map(|t| t.claim(at, n, self.srate)).collect();
        legs.iter().zip(patterns).map(|(s, p)| s.as_ref().map(|s| p.curve(at, n, s))).collect()
    }

    /// The mixer hands out `n` samples from `at` that carry no leg.
    pub fn skip_ul(&self, at: u64, n: usize) {
        self.tracks.lock().unwrap().ul.iter_mut().for_each(|t| {
            t.claim(at, n, self.srate);
        });
    }

    /// New motion (None: fading off) on every leg of the directions given,
    /// or on none. It holds from the first multiple of GRID at or after
    /// `at`, which is returned.
    pub fn set_at(
        &self,
        at: u64,
        dl: Option<&[Option<Motion>]>,
        ul: Option<&[Option<Motion>]>,
    ) -> Result<u64, String> {
        let mut st = self.tracks.lock().unwrap();
        let Tracks { dl: dt, ul: ut } = &mut *st;
        let mut legs: Vec<(&mut Track, Option<Motion>)> = Vec::new();
        for (t, m) in [(dt, dl), (ut, ul)] {
            if let Some(m) = m {
                legs.extend(t.iter_mut().zip(m.iter().copied()));
            }
        }
        let claimed = legs.iter().map(|(t, _)| t.claimed).max().unwrap_or(0);
        if at < claimed {
            return Err(format!("at {at} is too late: samples before {claimed} are already handed out"));
        }
        let Some(from) = at.checked_next_multiple_of(GRID) else {
            return Err(format!("at {at} is too large"));
        };
        if legs.iter().any(|(t, _)| t.next.len() >= MAX_PENDING) {
            return Err(format!("too many fading changes waiting ({MAX_PENDING})"));
        }
        for (t, m) in legs {
            // a later command for the same place takes the earlier one's
            let i = t.next.partition_point(|(p, _)| *p < from);
            match t.next.get_mut(i) {
                Some(c) if c.0 == from => c.1 = m,
                _ => t.next.insert(i, (from, m)),
            }
        }
        Ok(from)
    }
}

/// SplitMix64, as published: the whole generator, so that the pattern of a
/// seed is defined by docs/CONTRACT.md and not by a crate's version.
struct SplitMix64(u64);

impl SplitMix64 {
    /// Uniform in [0, 1), 53 bits.
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A plane wave: turns per wavelength travelled, and turns at distance 0.
struct Wave {
    rate: f64,
    start: f64,
}

impl Wave {
    fn at(&self, dist: f64) -> [f64; 2] {
        let turns = dist * self.rate + self.start;
        let (s, c) = libm::sincos(TAU * (turns - libm::floor(turns)));
        [c, s]
    }
}

pub struct Pattern {
    srate: f64,
    reflected: Vec<Wave>,
    direct: Wave,
    /// the last point worked out: (distance, k_db) and its factor
    last: Option<(f64, Option<f64>, [f32; 2])>,
}

impl Pattern {
    fn new(seed: u64, srate: f64) -> Self {
        let mut r = SplitMix64(seed);
        // one wave from each 1/32 of the circle, at a random place in it
        let mut wave = |m: f64, sectors: f64| Wave {
            rate: libm::cos(TAU * (m + r.unit()) / sectors),
            start: r.unit(),
        };
        let reflected = (0..WAVES).map(|m| wave(m as f64, WAVES as f64)).collect();
        Pattern { srate, reflected, direct: wave(0.0, 1.0), last: None }
    }

    /// The factor at a distance; its mean power over distance is 1.
    fn factor(&mut self, dist: f64, k_db: Option<f64>) -> [f32; 2] {
        if let Some((d, k, h)) = self.last {
            if d == dist && k == k_db {
                return h;
            }
        }
        let (mut re, mut im) = (0.0, 0.0);
        for w in &self.reflected {
            let [c, s] = w.at(dist);
            re += c;
            im += s;
        }
        let k = k_db.map_or(0.0, |db| libm::pow(10.0, db / 10.0));
        let spread = libm::sqrt(1.0 / (WAVES as f64 * (k + 1.0)));
        (re, im) = (re * spread, im * spread);
        if k_db.is_some() {
            let (a, [c, s]) = (libm::sqrt(k / (k + 1.0)), self.direct.at(dist));
            (re, im) = (re + a * c, im + a * s);
        }
        let h = [re as f32, im as f32];
        self.last = Some((dist, k_db, h));
        h
    }

    fn curve(&mut self, at: u64, n: usize, stretches: &[(u64, Option<Stretch>)]) -> Curve {
        let (first, end) = (at / GRID, at + n as u64);
        let mut lines = Vec::with_capacity(n / GRID as usize + 2);
        let mut s = 0;
        for cell in first..end.div_ceil(GRID) {
            let p = cell * GRID;
            while stretches.get(s + 1).is_some_and(|x| x.0 <= p) {
                s += 1;
            }
            lines.push(stretches[s].1.map(|st| {
                let a = self.factor(st.dist_at(p, self.srate), st.motion.k_db);
                let b = self.factor(st.dist_at(p + GRID, self.srate), st.motion.k_db);
                Line { a, d: [b[0] - a[0], b[1] - a[1]] }
            }));
        }
        Curve { first, lines }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    a: [f32; 2], // at the grid point
    d: [f32; 2], // from there to the next one
}

/// The factor over the positions of one claim: a line per grid cell, None
/// where fading is off.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    first: u64, // the first line's cell number
    lines: Vec<Option<Line>>,
}

impl Curve {
    /// Multiply `n` cf32 samples at `src`, the first at position `at`, by
    /// `gain` and then by the factor; hand each result to `put(k, i, q)`.
    ///
    /// # Safety
    /// `src` holds `n` cf32 samples (any alignment).
    #[inline(always)]
    unsafe fn each(&self, at: u64, src: *const f32, n: usize, gain: f32, mut put: impl FnMut(usize, f32, f32)) {
        let mut k = 0;
        while k < n {
            let p = at + k as u64;
            let t0 = p % GRID;
            let run = ((GRID - t0) as usize).min(n - k);
            match self.lines[(p / GRID - self.first) as usize] {
                None => {
                    for j in k..k + run {
                        put(j, src.add(2 * j).read_unaligned() * gain, src.add(2 * j + 1).read_unaligned() * gain);
                    }
                }
                Some(l) => {
                    for j in 0..run {
                        let t = (t0 as u32 + j as u32) as f32 * (1.0 / GRID as f32);
                        let (hr, hi) = (l.a[0] + l.d[0] * t, l.a[1] + l.d[1] * t);
                        let x = src.add(2 * (k + j));
                        let (xr, xi) = (x.read_unaligned() * gain, x.add(1).read_unaligned() * gain);
                        put(k + j, xr * hr - xi * hi, xr * hi + xi * hr);
                    }
                }
            }
            k += run;
        }
    }

    /// Multiply `n` cf32 samples at `buf`, the first at position `at`.
    ///
    /// # Safety
    /// `buf` holds `n` cf32 samples (any alignment).
    pub unsafe fn apply(&self, at: u64, buf: *mut f32, n: usize) {
        self.each(at, buf, n, 1.0, |k, i, q| {
            buf.add(2 * k).write_unaligned(i);
            buf.add(2 * k + 1).write_unaligned(q);
        });
    }

    /// `n` samples of `src` times `gain` times the factor, written to `dst`
    /// (`first`) or added to it.
    ///
    /// # Safety
    /// `src` and `dst` each hold `n` cf32 samples (any alignment), apart.
    pub unsafe fn mix(&self, at: u64, src: *const f32, gain: f32, dst: *mut f32, n: usize, first: bool) {
        if first {
            self.each(at, src, n, gain, |k, i, q| {
                dst.add(2 * k).write_unaligned(i);
                dst.add(2 * k + 1).write_unaligned(q);
            });
        } else {
            self.each(at, src, n, gain, |k, i, q| {
                let d = dst.add(2 * k);
                d.write_unaligned(d.read_unaligned() + i);
                d.add(1).write_unaligned(d.add(1).read_unaligned() + q);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRATE: f64 = 11.52e6;

    fn go(doppler_hz: f64) -> Option<Motion> {
        Some(Motion { doppler_hz, k_db: None })
    }

    /// DL leg 0's factor for every sample of [0, total), in replies of `size`.
    fn play(f: &Fading, total: u64, size: usize) -> Vec<[f32; 2]> {
        let (mut out, mut at, mut p) = (Vec::new(), 0, f.dl_pattern(0));
        while at < total {
            let n = size.min((total - at) as usize);
            let mut x = [1f32, 0.0].repeat(n);
            if let Some(c) = f.claim_dl(0, at, n, &mut p) {
                unsafe { c.apply(at, x.as_mut_ptr(), n) };
            }
            out.extend(x.chunks(2).map(|c| [c[0], c[1]]));
            at += n as u64;
        }
        out
    }

    fn power(h: [f32; 2]) -> f64 {
        (h[0] as f64).powi(2) + (h[1] as f64).powi(2)
    }

    #[test]
    fn the_generator_is_the_published_one() {
        // SplitMix64's first output for seed 0 is 0xE220A8397B1DCDAF
        assert_eq!(SplitMix64(0).unit(), (0xE220_A839_7B1D_CDAFu64 >> 11) as f64 / (1u64 << 53) as f64);
    }

    #[test]
    fn reply_sizes_do_not_matter() {
        let run = |size| {
            let f = Fading::new(1, SRATE, 3);
            f.set_at(1000, Some(&[go(400.0)]), None).unwrap();
            f.set_at(5000, Some(&[go(30.0)]), None).unwrap();
            f.set_at(9000, Some(&[None]), None).unwrap();
            play(&f, 12_000, size)
        };
        let want = run(12_000);
        for size in [1, 7, 255, 256, 257, 4096] {
            assert!(run(size) == want, "replies of {size}");
        }
        assert!(want[..1024].iter().all(|h| *h == [1.0, 0.0]), "off before the grid point");
        assert!(want[1024] != [1.0, 0.0] && want[9215] != [1.0, 0.0]);
        assert!(want[9216..].iter().all(|h| *h == [1.0, 0.0]), "off again");
    }

    #[test]
    fn a_command_sent_later_gives_the_same() {
        let all = Fading::new(1, SRATE, 3);
        all.set_at(0, Some(&[go(400.0)]), None).unwrap();
        all.set_at(1001, Some(&[go(30.0)]), None).unwrap();
        let want = play(&all, 4000, 4000);
        let f = Fading::new(1, SRATE, 3);
        f.set_at(0, Some(&[go(400.0)]), None).unwrap();
        let mut p = f.dl_pattern(0);
        let mut x = [1f32, 0.0].repeat(4000);
        for (at, n) in [(0u64, 1001usize), (1001, 2999)] {
            if at > 0 {
                // the cell is part handed out: the change waits for the next
                assert_eq!(f.set_at(at, Some(&[go(30.0)]), None).unwrap(), 1024);
            }
            let c = f.claim_dl(0, at, n, &mut p).unwrap();
            unsafe { c.apply(at, x.as_mut_ptr().add(2 * at as usize), n) };
        }
        assert!(x.chunks(2).zip(&want).all(|(a, b)| a == b));
    }

    #[test]
    fn slower_is_the_same_pattern_stretched_and_zero_keeps_it() {
        let at = |doppler: f64, p: u64| {
            let f = Fading::new(1, SRATE, 0);
            f.set_at(0, Some(&[go(doppler)]), None).unwrap();
            f.set_at(p, Some(&[go(0.0)]), None).unwrap();
            let mut pt = f.dl_pattern(0);
            let hs = [0u64, 1_000_000].map(|more| {
                let mut x = [1f32, 0.0];
                unsafe { f.claim_dl(0, p + more, 1, &mut pt).unwrap().apply(p + more, x.as_mut_ptr(), 1) };
                x
            });
            assert_eq!(hs[0], hs[1], "stopped: the fade stays");
            hs[0]
        };
        assert_eq!(at(100.0, 256 * 1000), at(50.0, 256 * 2000));
        assert_ne!(at(100.0, 256 * 1000), at(50.0, 256 * 1000));
    }

    #[test]
    fn off_and_on_starts_the_pattern_again() {
        let f = Fading::new(1, SRATE, 0);
        f.set_at(0, Some(&[go(500.0)]), None).unwrap();
        f.set_at(51_200, Some(&[None]), None).unwrap();
        f.set_at(102_400, Some(&[go(500.0)]), None).unwrap();
        let h = play(&f, 110_000, 10_000);
        assert_eq!(h[0], h[102_400]);
        assert_ne!(h[0], h[51_199]);
    }

    #[test]
    fn late_is_refused_on_every_leg() {
        let f = Fading::new(2, SRATE, 0);
        f.claim_dl(1, 0, 10, &mut f.dl_pattern(1));
        let both = [go(1.0), go(1.0)];
        assert_eq!(
            f.set_at(9, Some(&both), Some(&both)).unwrap_err(),
            "at 9 is too late: samples before 10 are already handed out"
        );
        let mut ps = [f.ul_pattern(0), f.ul_pattern(1)];
        assert_eq!(f.claim_ul(0, 1000, &mut ps), vec![None, None]);
        assert_eq!(f.set_at(1000, Some(&both), Some(&both)), Ok(1024));
        assert!(f.set_at(u64::MAX, Some(&both), None).is_err());
    }

    #[test]
    fn claiming_again_gives_the_same() {
        let f = Fading::new(1, SRATE, 0);
        f.set_at(300, Some(&[go(200.0)]), None).unwrap();
        let mut p = f.dl_pattern(0);
        let first = f.claim_dl(0, 0, 2000, &mut p); // the send fails
        assert!(first.is_some());
        assert_eq!(f.claim_dl(0, 0, 2000, &mut p), first);
    }

    #[test]
    fn legs_differ_and_so_do_seeds() {
        let h = |p: &mut Pattern| p.factor(0.0, None);
        let (a, b) = (Fading::new(2, SRATE, 0), Fading::new(2, SRATE, 1));
        let all = [
            h(&mut a.dl_pattern(0)), h(&mut a.dl_pattern(1)), h(&mut a.ul_pattern(0)),
            h(&mut a.ul_pattern(1)), h(&mut b.dl_pattern(0)), h(&mut b.ul_pattern(0)),
        ];
        for i in 0..all.len() {
            assert!(!all[..i].contains(&all[i]), "{i}");
        }
        assert_eq!(h(&mut a.dl_pattern(0)), all[0]);
    }

    #[test]
    fn mean_power_is_one_with_and_without_a_direct_path() {
        for k_db in [None, Some(0.0), Some(10.0)] {
            let mut sum = 0.0;
            for seed in 0..40 {
                let mut p = Pattern::new(seed, SRATE);
                sum += (0..500).map(|i| power(p.factor(i as f64 * 0.37, k_db))).sum::<f64>();
            }
            let mean = sum / 20_000.0;
            assert!((mean - 1.0).abs() < 0.03, "{k_db:?}: {mean}");
        }
        // all direct path: no fading left
        let mut p = Pattern::new(0, SRATE);
        assert!((0..100).all(|i| (power(p.factor(i as f64 * 0.37, Some(MAX_K_DB))) - 1.0).abs() < 1e-3));
    }
}
