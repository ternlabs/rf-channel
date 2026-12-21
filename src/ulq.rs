// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The UL side: one bounded queue per UE leg, one mixer
// that sums them for the gNB.
//
// - The mixer takes the smallest amount every UP leg holds: the sum at
//   position p needs every live UE's sample p. A down leg
//   adds nothing (as if zeros were substituted: x + 0 is x), and what it
//   held when it went down is dropped. With every leg down there is no sum
//   to wait for: wait_all says so and the mixer serves paced zeros.
// - Queues are short on purpose: a leg asks its UE
//   for more only while it holds under `target`. The physical capacity is
//   larger so that a reply bigger than the request still fits.
// - One lock and one condvar for all of it: the mixer waits on "every
//   queue non-empty", which no per-queue condvar can express.
// - Copies happen outside the lock, by the same region rule as the DL ring:
//   a leg writes only past its write position, the mixer reads only below
//   it, and only the mixer moves read positions.
// - `mpos` is the sum's stream position (what the gNB was handed, zeros
//   included): the splice's time base. A leg joins (comes up) only while
//   the mixer is between sums (`busy` false), so the position its first
//   sample lands at is exactly `mpos` at the join.

use crate::fading::Curve;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub struct UlQueues {
    bufs: Vec<UnsafeCell<Box<[f32]>>>,
    cap: u64,
    target: u64,
    st: Mutex<St>,
    cv: Condvar,
    /// probe: bit i set = up leg i was still empty on the last check before
    /// wait_all's wait ended (the legs the sum waited on); 0 = no wait
    held_by: AtomicU64,
}

struct St {
    q: Vec<(u64, u64)>, // per leg: (read, write) stream positions
    down: Vec<bool>,
    mpos: u64,  // the sum's stream position
    busy: bool, // the mixer is between wait_all and mix_into / release
}

unsafe impl Sync for UlQueues {}

impl UlQueues {
    pub fn new(n: usize, cap: usize, target: usize) -> Self {
        assert!(target <= cap);
        UlQueues {
            bufs: (0..n)
                .map(|_| UnsafeCell::new(vec![0f32; 2 * cap].into_boxed_slice()))
                .collect(),
            cap: cap as u64,
            target: target as u64,
            st: Mutex::new(St { q: vec![(0, 0); n], down: vec![false; n], mpos: 0, busy: false }),
            cv: Condvar::new(),
            held_by: AtomicU64::new(0),
        }
    }

    pub fn target(&self) -> u64 {
        self.target
    }

    /// Leg `i`: wait up to `timeout` until it holds at most `level`. Returns
    /// (held, free).
    pub fn wait_level(&self, i: usize, level: u64, timeout: Duration) -> (u64, u64) {
        let st = self.st.lock().unwrap();
        let (st, _) = self
            .cv
            .wait_timeout_while(st, timeout, |st| st.q[i].1 - st.q[i].0 > level)
            .unwrap();
        let held = st.q[i].1 - st.q[i].0;
        (held, self.cap - held)
    }

    /// Leg `i`: append `n` samples of raw cf32 bytes. `n` <= free, as seen
    /// in wait_level (only the mixer frees, so free only grows meanwhile).
    pub fn write(&self, i: usize, bytes: &[u8], n: usize) {
        debug_assert!(bytes.len() >= 8 * n);
        let w = self.st.lock().unwrap().q[i].1;
        let start = (w % self.cap) as usize;
        let first = n.min(self.cap as usize - start);
        unsafe {
            let base = (*self.bufs[i].get()).as_mut_ptr() as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(8 * start), 8 * first);
            std::ptr::copy_nonoverlapping(bytes.as_ptr().add(8 * first), base, 8 * (n - first));
        }
        self.st.lock().unwrap().q[i].1 += n as u64;
        self.cv.notify_all();
    }

    /// Leg `i`, on its own thread: down. A leg writes only while up, and
    /// goes down only between writes.
    pub fn set_down(&self, i: usize) {
        self.st.lock().unwrap().down[i] = true;
        self.cv.notify_all();
    }

    /// Leg `i` comes up, empty, between two sums: returns the stream
    /// position its next written sample will land at.
    pub fn join(&self, i: usize) -> u64 {
        let st = self.st.lock().unwrap();
        let mut st = self.cv.wait_while(st, |st| st.busy).unwrap();
        st.down[i] = false;
        st.q[i].0 = st.q[i].1;
        let p = st.mpos;
        drop(st);
        self.cv.notify_all();
        p
    }

    /// Mixer: the sum it took from wait_all was `zeros` of substitution
    /// (or nothing): count them and let legs join again.
    pub fn release(&self, zeros: u64) {
        let mut st = self.st.lock().unwrap();
        st.mpos += zeros;
        st.busy = false;
        drop(st);
        self.cv.notify_all();
    }

    /// Mixer: wait up to `timeout` until every up queue holds something.
    /// Returns None when every leg is down, else (the amount every up queue
    /// holds, 0 on timeout; which legs are up). Down queues are emptied
    /// here: the mixer is their only reader and is not mid-copy, and a down
    /// leg is not writing. Every return makes the mixer busy until its
    /// mix_into or release.
    pub fn wait_all(&self, timeout: Duration) -> Option<(u64, Vec<bool>)> {
        let st = self.st.lock().unwrap();
        let mut held = 0u64;
        let (mut st, _) = self
            .cv
            .wait_timeout_while(st, timeout, |st| {
                let wait = !st.down.iter().all(|&d| d)
                    && st.q.iter().zip(&st.down).any(|((r, w), &d)| !d && w == r);
                if wait {
                    held = st.q.iter().zip(&st.down).enumerate()
                        .filter(|(_, ((r, w), &d))| !d && w == r)
                        .fold(0, |m, (i, _)| m | 1 << i);
                }
                wait
            })
            .unwrap();
        self.held_by.store(held, Ordering::Relaxed);
        st.busy = true;
        let St { q, down, .. } = &mut *st;
        for (q, &d) in q.iter_mut().zip(down.iter()) {
            if d {
                q.0 = q.1;
            }
        }
        if down.iter().all(|&d| d) {
            return None;
        }
        let held = q.iter().zip(down.iter()).filter(|(_, &d)| !d).map(|((r, w), _)| w - r);
        Some((held.min().unwrap_or(0), down.iter().map(|&d| !d).collect()))
    }

    /// Mixer: the sum's stream position, where its next sample goes.
    pub fn pos(&self) -> u64 {
        self.st.lock().unwrap().mpos
    }

    /// Probe: the legs the last wait_all waited on (bit per leg).
    pub fn held_by(&self) -> u64 {
        self.held_by.load(Ordering::Relaxed)
    }

    /// Mixer: sum the next `n` samples of every queue in `up`, each times
    /// its gain, into `out` (8n bytes, any alignment), then consume them.
    /// `n` and `up` as wait_all returned them; at least one leg is up.
    /// `pieces` are (samples, gain per leg), `n` samples in all. A leg with a
    /// curve is multiplied by that too, after its gain.
    ///
    /// Order and rounding: each leg is multiplied first (x * g per
    /// component), then added leg 0, 1, 2..., so a gain of 1 is bit-exact.
    pub fn mix_into(
        &self,
        n: usize,
        up: &[bool],
        pieces: &[(usize, Vec<f32>)],
        curves: &[Option<Curve>],
        out: *mut u8,
    ) {
        debug_assert_eq!(pieces.iter().map(|p| p.0).sum::<usize>(), n);
        let out = out as *mut f32;
        let (reads, at): (Vec<u64>, u64) = {
            let st = self.st.lock().unwrap();
            (st.q.iter().map(|(r, _)| *r).collect(), st.mpos)
        };
        let first = up.iter().position(|&u| u).expect("a leg is up");
        let mut done = 0usize;
        let mut pieces = pieces.iter();
        let (mut end, mut gains) = (0usize, &[][..]);
        while done < n {
            if done == end {
                let (len, g) = pieces.next().expect("the pieces cover n");
                (end, gains) = (end + len, &g[..]);
            }
            // the longest run before the gains change or any queue wraps
            let run = reads
                .iter()
                .zip(up)
                .filter(|(_, &u)| u)
                .map(|(&r, _)| (self.cap - (r + done as u64) % self.cap) as usize)
                .min()
                .unwrap()
                .min(end - done);
            unsafe {
                let dst = out.add(2 * done);
                for (i, (&r, &g)) in reads.iter().zip(gains).enumerate() {
                    if !up[i] {
                        continue;
                    }
                    let start = ((r + done as u64) % self.cap) as usize;
                    let src = (*self.bufs[i].get()).as_ptr().add(2 * start);
                    if let Some(curve) = &curves[i] {
                        curve.mix(at + done as u64, src, g, dst, run, i == first);
                    } else if i == first {
                        for k in 0..2 * run {
                            dst.add(k).write_unaligned(*src.add(k) * g);
                        }
                    } else {
                        for k in 0..2 * run {
                            let acc = dst.add(k).read_unaligned();
                            dst.add(k).write_unaligned(acc + *src.add(k) * g);
                        }
                    }
                }
            }
            done += run;
        }
        let mut st = self.st.lock().unwrap();
        for (q, &u) in st.q.iter_mut().zip(up) {
            if u {
                q.0 += n as u64;
            }
        }
        st.mpos += n as u64;
        st.busy = false;
        drop(st);
        self.cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_millis(1);

    fn cf32(re: &[f32], im: f32) -> Vec<u8> {
        re.iter()
            .flat_map(|r| r.to_le_bytes().into_iter().chain(im.to_le_bytes()))
            .collect()
    }

    fn mix(q: &UlQueues, n: usize, gains: &[f32]) -> Vec<f32> {
        let mut out = vec![0f32; 2 * n];
        let up = vec![true; gains.len()];
        q.mix_into(n, &up, &[(n, gains.to_vec())], &vec![None; gains.len()], out.as_mut_ptr() as *mut u8);
        out
    }

    #[test]
    fn mixer_waits_for_every_leg_and_takes_the_least() {
        let q = UlQueues::new(2, 8, 4);
        q.write(0, &cf32(&[1.0, 2.0, 3.0], 1.0), 3);
        assert_eq!(q.wait_all(T), Some((0, vec![true, true])), "leg 1 is empty: no sum");
        q.write(1, &cf32(&[10.0, 20.0], 2.0), 2);
        assert_eq!(q.wait_all(T), Some((2, vec![true, true])));
        assert_eq!(mix(&q, 2, &[1.0, 1.0]), vec![11.0, 3.0, 22.0, 3.0]);
        assert_eq!(q.wait_level(0, 4, T), (1, 7));
    }

    #[test]
    fn gains_then_sum_in_leg_order() {
        let q = UlQueues::new(2, 8, 4);
        q.write(0, &cf32(&[4.0], 1.0), 1);
        q.write(1, &cf32(&[8.0], 1.0), 1);
        assert_eq!(mix(&q, 1, &[0.5, 0.25]), vec![4.0, 0.75]);
    }

    #[test]
    fn gains_change_inside_one_sum() {
        let q = UlQueues::new(2, 4, 4);
        q.write(0, &cf32(&[0.0; 2], 0.0), 2);
        q.write(1, &cf32(&[0.0; 2], 0.0), 2);
        mix(&q, 2, &[1.0, 1.0]); // both queues now wrap after 2
        q.write(0, &cf32(&[1.0; 4], 0.0), 4);
        q.write(1, &cf32(&[10.0; 4], 0.0), 4);
        assert_eq!(q.pos(), 2);
        let mut out = vec![0f32; 8];
        let pieces = [(1, vec![1.0, 1.0]), (3, vec![0.5, 0.25])];
        q.mix_into(4, &[true, true], &pieces, &[None, None], out.as_mut_ptr() as *mut u8);
        assert_eq!(out.chunks(2).map(|c| c[0]).collect::<Vec<_>>(), vec![11.0, 3.0, 3.0, 3.0]);
        assert_eq!(q.pos(), 6);
    }

    #[test]
    fn wraps_per_queue_at_different_offsets() {
        let q = UlQueues::new(2, 4, 4);
        q.write(0, &cf32(&[0.0, 1.0, 2.0], 0.0), 3);
        q.write(1, &cf32(&[0.0], 0.0), 1);
        mix(&q, 1, &[1.0, 1.0]); // leg 0 at 1, leg 1 at 1
        q.write(1, &cf32(&[0.0, 0.0, 0.0], 0.0), 3); // leg 1 written to 4
        q.write(0, &cf32(&[3.0, 4.0], 0.0), 2); // leg 0 wraps: written to 5
        assert_eq!(q.wait_all(T), Some((3, vec![true, true])));
        let got: Vec<f32> = mix(&q, 3, &[1.0, 1.0]).chunks(2).map(|c| c[0]).collect();
        assert_eq!(got, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn down_leg_is_skipped_and_emptied() {
        let q = UlQueues::new(2, 8, 4);
        q.write(0, &cf32(&[1.0, 2.0], 0.0), 2);
        q.write(1, &cf32(&[9.0], 0.0), 1);
        q.set_down(1);
        let (n, up) = q.wait_all(T).unwrap();
        assert_eq!((n, up.clone()), (2, vec![true, false]));
        assert_eq!(q.wait_level(1, 8, T).0, 0, "stale samples dropped");
        let mut out = vec![0f32; 4];
        q.mix_into(2, &up, &[(2, vec![1.0, 1.0])], &[None, None], out.as_mut_ptr() as *mut u8);
        assert_eq!(out, vec![1.0, 0.0, 2.0, 0.0], "leg 0 alone");
        q.set_down(0);
        assert_eq!(q.wait_all(T), None, "all down: paced zeros, no wait");
        q.release(3);
        assert_eq!(q.join(1), 5, "2 mixed + 3 zeros: the splice's time base");
        q.write(1, &cf32(&[5.0], 0.0), 1);
        assert_eq!(q.wait_all(T), Some((1, vec![false, true])));
    }

    #[test]
    fn join_waits_for_the_mixer_between_sums() {
        let q = std::sync::Arc::new(UlQueues::new(2, 8, 4));
        q.set_down(0);
        q.set_down(1);
        assert_eq!(q.wait_all(T), None);
        let q2 = q.clone();
        let t = std::thread::spawn(move || q2.join(0));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!t.is_finished(), "the mixer is mid-serve: no join yet");
        q.release(7);
        assert_eq!(t.join().unwrap(), 7, "lands after the zeros just served");
    }

    #[test]
    fn leg_waits_until_drained_to_its_level() {
        let q = UlQueues::new(1, 8, 4);
        q.write(0, &cf32(&[0.0; 6], 0.0), 6);
        assert_eq!(q.wait_level(0, 2, T), (6, 2), "times out, still full");
        mix(&q, 4, &[1.0]);
        assert_eq!(q.wait_level(0, 2, T), (2, 6));
    }
}
