// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// Channel gains on the stream's own time. Each leg (a UE's DL, a UE's UL)
// has the gain in force and a list of changes to come, each at a stream
// position: the gNB's DL position for a DL leg as its receiver sees it (its
// delay included), the sum's position for a UL leg.
//
// - A leg claims the positions it is about to hand out and gets them back
//   in pieces of one gain each, so a timed change lands on its exact sample
//   whatever the request sizes and the clock speed.
// - A timed command is refused, for every leg it names, when one of them
//   has already claimed its position: never applied late, never in part.
//   The check and the claims share one lock, so there is no gap between
//   them. A leg takes it once per reply.
// - A claim does not use up the changes inside it. A reply that could not
//   be sent is claimed again from the same position, and must come out the
//   same.
// - A command without a position takes effect at the next claim of each leg
//   (set_gains without "at"). Changes still to come stay.

use std::collections::VecDeque;
use std::sync::Mutex;

/// Changes waiting per leg. A sender that gets here runs far ahead of the
/// stream, or the stream has stopped.
const MAX_PENDING: usize = 4096;

struct Timeline {
    now: f64,                   // in force at the last claim's start
    claimed: u64,               // every position below this was handed out
    next: VecDeque<(u64, f64)>, // (position, gain), by position
}

impl Timeline {
    fn new(g: f64) -> Self {
        Timeline { now: g, claimed: 0, next: VecDeque::new() }
    }

    /// Changes at or before `at` are in force from now on.
    fn settle(&mut self, at: u64) {
        while let Some(&(p, g)) = self.next.front() {
            if p > at {
                break;
            }
            self.now = g;
            self.next.pop_front();
        }
    }

    /// Hand out `n` samples from `at`: (samples, gain) pieces, in order.
    fn claim(&mut self, at: u64, n: usize) -> Vec<(usize, f32)> {
        self.settle(at);
        let end = at + n as u64;
        self.claimed = self.claimed.max(end);
        let (mut pieces, mut from, mut g) = (Vec::with_capacity(1), at, self.now);
        for &(p, next) in self.next.iter().take_while(|(p, _)| *p < end) {
            if p > from {
                pieces.push(((p - from) as usize, g as f32));
            }
            (from, g) = (p, next);
        }
        pieces.push(((end - from) as usize, g as f32));
        pieces
    }

    /// The gain of the last sample handed out, or what an untimed command
    /// has set since.
    fn in_force(&self) -> f64 {
        self.next.iter().take_while(|(p, _)| *p < self.claimed).last().map_or(self.now, |c| c.1)
    }

    fn set_now(&mut self, g: f64) {
        if let Some(last) = self.claimed.checked_sub(1) {
            self.settle(last); // handed out already: must not undo this one
        }
        self.now = g;
    }

    /// After any change at the same position: the later command wins.
    fn set_at(&mut self, at: u64, g: f64) {
        let i = self.next.partition_point(|(p, _)| *p <= at);
        self.next.insert(i, (at, g));
    }
}

struct Legs {
    dl: Vec<Timeline>,
    ul: Vec<Timeline>,
}

pub struct Gains(Mutex<Legs>);

impl Gains {
    pub fn new(dl: &[f64], ul: &[f64]) -> Self {
        let t = |v: &[f64]| v.iter().map(|&g| Timeline::new(g)).collect();
        Gains(Mutex::new(Legs { dl: t(dl), ul: t(ul) }))
    }

    /// DL leg `i` is about to hand out `n` samples from `at`.
    pub fn claim_dl(&self, i: usize, at: u64, n: usize) -> Vec<(usize, f32)> {
        self.0.lock().unwrap().dl[i].claim(at, n)
    }

    /// DL leg `i` is down and dragged along: its next claim starts at `at`
    /// or later, so changes before it need not be kept.
    pub fn skip_dl(&self, i: usize, at: u64) {
        self.0.lock().unwrap().dl[i].settle(at);
    }

    /// The mixer is about to hand out `n` samples of the sum from `at`:
    /// (samples, gain per leg) pieces, cut wherever any leg changes.
    pub fn claim_ul(&self, at: u64, n: usize) -> Vec<(usize, Vec<f32>)> {
        let legs: Vec<_> = self.0.lock().unwrap().ul.iter_mut().map(|t| t.claim(at, n)).collect();
        let mut heads: Vec<(usize, usize)> = legs.iter().map(|p| (0, p[0].0)).collect(); // (piece, left in it)
        let (mut out, mut left) = (Vec::with_capacity(1), n);
        loop {
            let run = heads.iter().map(|h| h.1).min().unwrap_or(left).min(left);
            out.push((run, heads.iter().zip(&legs).map(|(h, p)| p[h.0].1).collect()));
            left -= run;
            if left == 0 {
                return out;
            }
            for (h, p) in heads.iter_mut().zip(&legs) {
                h.1 -= run;
                if h.1 == 0 {
                    *h = (h.0 + 1, p[h.0 + 1].0);
                }
            }
        }
    }

    /// Untimed: from each leg's next claim on.
    pub fn set_dl(&self, g: &[f64]) {
        self.0.lock().unwrap().dl.iter_mut().zip(g).for_each(|(t, &g)| t.set_now(g));
    }
    pub fn set_ul(&self, g: &[f64]) {
        self.0.lock().unwrap().ul.iter_mut().zip(g).for_each(|(t, &g)| t.set_now(g));
    }

    /// From sample `at` on, on every leg of the directions given, or on none.
    pub fn set_at(&self, at: u64, dl: Option<&[f64]>, ul: Option<&[f64]>) -> Result<(), String> {
        let mut st = self.0.lock().unwrap();
        let Legs { dl: dt, ul: ut } = &mut *st;
        let mut legs: Vec<(&mut Timeline, f64)> = Vec::new();
        for (t, g) in [(dt, dl), (ut, ul)] {
            if let Some(g) = g {
                legs.extend(t.iter_mut().zip(g.iter().copied()));
            }
        }
        let claimed = legs.iter().map(|(t, _)| t.claimed).max().unwrap_or(0);
        if at < claimed {
            return Err(format!("at {at} is too late: samples before {claimed} are already handed out"));
        }
        if legs.iter().any(|(t, _)| t.next.len() >= MAX_PENDING) {
            return Err(format!("too many gain changes waiting ({MAX_PENDING})"));
        }
        for (t, g) in legs {
            t.set_at(at, g);
        }
        Ok(())
    }

    /// The gains in force, (dl, ul): get_state's.
    pub fn in_force(&self) -> (Vec<f64>, Vec<f64>) {
        let st = self.0.lock().unwrap();
        let f = |v: &[Timeline]| v.iter().map(Timeline::in_force).collect();
        (f(&st.dl), f(&st.ul))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every sample's gain over [0, total), claimed in replies of `size`.
    fn play(g: &Gains, total: u64, size: usize) -> Vec<f32> {
        let (mut out, mut at) = (Vec::new(), 0);
        while at < total {
            let n = size.min((total - at) as usize);
            for (len, v) in g.claim_dl(0, at, n) {
                out.extend(std::iter::repeat(v).take(len));
            }
            at += n as u64;
        }
        out
    }

    #[test]
    fn a_timed_change_lands_on_its_sample_for_any_reply_size() {
        let want: Vec<f32> = (0..40).map(|p| if p < 7 { 1.0 } else if p < 20 { 0.5 } else { 0.25 }).collect();
        for size in [1, 3, 7, 8, 20, 40] {
            let g = Gains::new(&[1.0], &[1.0]);
            g.set_at(20, Some(&[0.25]), None).unwrap(); // sent out of order
            g.set_at(7, Some(&[0.5]), None).unwrap();
            assert_eq!(play(&g, 40, size), want, "replies of {size}");
        }
    }

    #[test]
    fn late_is_refused_on_every_leg() {
        let g = Gains::new(&[1.0, 1.0], &[1.0, 1.0]);
        g.claim_dl(1, 0, 10); // one leg of four has got this far
        let e = g.set_at(9, Some(&[0.5, 0.5]), Some(&[0.5, 0.5])).unwrap_err();
        assert_eq!(e, "at 9 is too late: samples before 10 are already handed out");
        assert_eq!(g.claim_dl(0, 0, 20), vec![(20, 1.0)]);
        assert_eq!(g.claim_ul(0, 20), vec![(20, vec![1.0, 1.0])]);
        g.set_at(20, Some(&[0.5, 0.5]), Some(&[0.5, 0.5])).unwrap(); // the first one free
        assert_eq!(g.claim_dl(0, 20, 5), vec![(5, 0.5)]);
    }

    #[test]
    fn a_direction_not_named_is_not_checked() {
        let g = Gains::new(&[1.0], &[1.0]);
        g.claim_dl(0, 0, 100);
        g.set_at(5, None, Some(&[0.5])).unwrap();
        assert_eq!(g.claim_ul(0, 10), vec![(5, vec![1.0]), (5, vec![0.5])]);
    }

    #[test]
    fn claiming_again_gives_the_same() {
        let g = Gains::new(&[1.0], &[1.0]);
        g.set_at(4, Some(&[0.5]), None).unwrap();
        let first = g.claim_dl(0, 0, 10); // the send fails
        assert_eq!(first, vec![(4, 1.0), (6, 0.5)]);
        assert_eq!(g.claim_dl(0, 0, 10), first);
        assert_eq!(g.claim_dl(0, 10, 10), vec![(10, 0.5)]);
    }

    #[test]
    fn the_sum_is_cut_where_any_leg_changes() {
        let g = Gains::new(&[1.0, 1.0], &[1.0, 1.0]);
        g.set_at(13, None, Some(&[0.5, 1.0])).unwrap();
        g.set_at(16, None, Some(&[0.5, 0.25])).unwrap();
        assert_eq!(
            g.claim_ul(10, 10),
            vec![(3, vec![1.0, 1.0]), (3, vec![0.5, 1.0]), (4, vec![0.5, 0.25])]
        );
    }

    #[test]
    fn untimed_holds_from_the_next_claim_until_a_timed_one() {
        let g = Gains::new(&[1.0], &[1.0]);
        g.set_at(5, Some(&[0.5]), None).unwrap();
        g.set_at(15, Some(&[0.25]), None).unwrap();
        g.claim_dl(0, 0, 10);
        assert_eq!(g.in_force().0, vec![0.5]);
        g.set_dl(&[0.75]); // the change at 5 is past and must not undo this
        assert_eq!(g.in_force().0, vec![0.75]);
        assert_eq!(g.claim_dl(0, 10, 10), vec![(5, 0.75), (5, 0.25)]);
        assert_eq!(g.in_force().0, vec![0.25]);
    }

    #[test]
    fn the_later_command_wins_at_one_position() {
        let g = Gains::new(&[1.0], &[1.0]);
        g.set_at(4, Some(&[0.5]), None).unwrap();
        g.set_at(4, Some(&[0.25]), None).unwrap();
        assert_eq!(g.claim_dl(0, 0, 8), vec![(4, 1.0), (4, 0.25)]);
    }

    #[test]
    fn a_down_leg_does_not_fill_up() {
        let g = Gains::new(&[1.0], &[1.0]);
        for p in 0..MAX_PENDING as u64 {
            g.set_at(p, Some(&[0.5]), None).unwrap();
        }
        assert!(g.set_at(9999, Some(&[0.25]), None).unwrap_err().starts_with("too many"));
        g.skip_dl(0, MAX_PENDING as u64);
        g.set_at(9999, Some(&[0.25]), None).unwrap();
        assert_eq!(g.claim_dl(0, 9990, 10), vec![(9, 0.5), (1, 0.25)]);
    }
}
