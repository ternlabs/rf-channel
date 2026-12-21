// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// Gaussian noise for one receiver: I and Q each have standard deviation
// amplitude / sqrt(2), so the complex power is amplitude^2.
//
// - NOISE_POOL = 0: every sample drawn, ziggurat normals from
//   xoshiro256++.
// - NOISE_POOL > 0: one unit-power table drawn at start; each reply reads
//   it from a random offset. The amplitude is a multiplier,
//   so set_noise costs nothing.
//
// The amplitude is shared with the control thread (f32 bits in an atomic);
// each receiver owns its generator. Seeds (seed()): DL UE i draws from
// seed i, the UL from 99, so a run's noise repeats run to run. NOISE_SEED
// moves every leg to its own block of 1000 seeds: two runs with the same
// base get the same noise, two with different bases share no generator.

use rand::{Rng, SeedableRng};
use rand_distr::StandardNormal;
use rand_xoshiro::Xoshiro256PlusPlus;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

pub struct Amplitude(AtomicU32);

impl Amplitude {
    pub fn new(a: f64) -> Arc<Self> {
        Arc::new(Amplitude(AtomicU32::new((a as f32).to_bits())))
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
    pub fn set(&self, a: f64) {
        self.0.store((a as f32).to_bits(), Ordering::Relaxed);
    }
}

pub struct Noise {
    amp: Arc<Amplitude>,
    rng: Xoshiro256PlusPlus,
    pool: Vec<f32>, // interleaved I/Q, unit complex power; empty = draw each
}

/// The largest NOISE_SEED: base * 1000 + 99 stays far inside u64.
pub const SEED_BASE_MAX: i64 = 999_999_999;
/// The UL mixer's leg number (DL legs are 0..N, N is at most a few).
pub const UL_LEG: u64 = 99;

/// A generator's seed: leg i of base b is b * 1000 + i.
pub fn seed(base: u64, leg: u64) -> u64 {
    base * 1000 + leg
}

impl Noise {
    pub fn new(amp: Arc<Amplitude>, seed: u64, pool: usize) -> Self {
        let mut rng = Xoshiro256PlusPlus::seed_from_u64(seed);
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let pool = (0..2 * pool).map(|_| s * rng.sample::<f32, _>(StandardNormal)).collect();
        Noise { amp, rng, pool }
    }

    /// Add noise to `n` cf32 samples at `buf` (any alignment), in place:
    /// x + noise, after the gain. Amplitude 0 leaves them alone.
    pub fn add_into(&mut self, buf: *mut u8, n: usize) {
        let a = self.amp.get();
        if a == 0.0 || n == 0 {
            return;
        }
        let buf = buf as *mut f32;
        unsafe {
            if self.pool.is_empty() {
                let s = a * std::f32::consts::FRAC_1_SQRT_2;
                for k in 0..2 * n {
                    let z: f32 = self.rng.sample(StandardNormal);
                    let p = buf.add(k);
                    p.write_unaligned(p.read_unaligned() + s * z);
                }
            } else {
                let len = self.pool.len();
                let mut at = 2 * self.rng.gen_range(0..len / 2);
                let mut done = 0;
                while done < 2 * n {
                    let run = (2 * n - done).min(len - at);
                    for k in 0..run {
                        let p = buf.add(done + k);
                        p.write_unaligned(p.read_unaligned() + a * self.pool[at + k]);
                    }
                    done += run;
                    at = 0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn seeds_default_to_the_old_ones_and_bases_do_not_overlap() {
        assert_eq!((super::seed(0, 0), super::seed(0, 2), super::seed(0, super::UL_LEG)), (0, 2, 99));
        assert_eq!((super::seed(1, 0), super::seed(1, super::UL_LEG)), (1000, 1099));
        let top = super::SEED_BASE_MAX as u64;
        assert_eq!(super::seed(top, super::UL_LEG), 999_999_999_099);
    }

    use super::*;

    fn stats(pool: usize) -> (f64, f64, f64) {
        let mut nz = Noise::new(Amplitude::new(0.1), 1, pool);
        let n = 200_000;
        let mut v = vec![0.5f32; 2 * n];
        nz.add_into(v.as_mut_ptr() as *mut u8, n);
        let im: Vec<f64> = v.chunks(2).map(|c| c[1] as f64).collect();
        let re: Vec<f64> = v.chunks(2).map(|c| c[0] as f64).collect();
        let mean = im.iter().sum::<f64>() / n as f64;
        let var = |x: &[f64]| {
            let m = x.iter().sum::<f64>() / n as f64;
            x.iter().map(|y| (y - m) * (y - m)).sum::<f64>() / n as f64
        };
        (mean, var(&re), var(&im))
    }

    #[test]
    fn complex_power_is_amplitude_squared_drawn() {
        // per component amplitude^2 / 2 = 0.005
        let (mean, vr, vi) = stats(0);
        assert!((mean - 0.5).abs() < 0.001, "{mean}");
        assert!((vr - 0.005).abs() < 0.0002 && (vi - 0.005).abs() < 0.0002, "{vr} {vi}");
    }

    #[test]
    fn complex_power_is_amplitude_squared_pooled() {
        let (mean, vr, vi) = stats(1 << 16);
        assert!((mean - 0.5).abs() < 0.001, "{mean}");
        assert!((vr - 0.005).abs() < 0.0003 && (vi - 0.005).abs() < 0.0003, "{vr} {vi}");
    }

    #[test]
    fn amplitude_is_live_and_zero_is_off() {
        let amp = Amplitude::new(0.0);
        let mut nz = Noise::new(amp.clone(), 2, 0);
        let mut v = vec![1f32; 8];
        nz.add_into(v.as_mut_ptr() as *mut u8, 4);
        assert_eq!(v, vec![1f32; 8]);
        amp.set(0.5);
        nz.add_into(v.as_mut_ptr() as *mut u8, 4);
        assert!(v.iter().any(|&x| x != 1.0));
    }
}
