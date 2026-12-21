// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The DL fan-out: one writer (the gNB puller), N readers
// (the UE DL legs), indexed by absolute stream position, because position
// is time to every radio on the other end.
//
// - A reader's cursor is the stream position of the next sample it hands
//   out. UE_DL_DELAYS is a cursor that starts below 0: positions < 0 read
//   as zeros.
// - The writer never overwrites a sample some reader has not passed, so the
//   slowest reader holds the writer.
// - A down reader (its UE silent past UE_FAIL_MS, or gone) is dragged to
//   head - its delay on every write ("discarding" in its log line):
//   it holds the writer no more than a steady delayed reader does, and it
//   comes back up where the stream is now. Only the reader's own thread
//   flips its flag, and it reads only while up, so a drag never moves a
//   cursor under a copy.
// - Samples are copied outside the lock. The protocol keeps the regions
//   apart: the writer fills [head, head + n) only while n <= free, and those
//   slots last held positions every reader has passed; a reader reads only
//   [cursor, head) as published under the lock.

use std::cell::UnsafeCell;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub struct DlRing {
    buf: UnsafeCell<Box<[f32]>>, // interleaved I/Q, 2 * cap floats
    cap: u64,
    st: Mutex<State>,
    data: Condvar,  // writer -> readers: head moved
    space: Condvar, // readers -> writer: a cursor moved
}

// Shared across threads by the region protocol above.
unsafe impl Sync for DlRing {}

struct State {
    head: u64,
    cursors: Vec<i64>,
    delays: Vec<i64>,
    down: Vec<bool>,
}

impl State {
    fn drag(&mut self, r: usize) {
        let to = self.head as i64 - self.delays[r];
        self.cursors[r] = self.cursors[r].max(to);
    }
}

impl DlRing {
    /// `delays[i]`: reader i starts `delays[i]` zeros before the stream.
    pub fn new(cap: usize, delays: &[u64]) -> Self {
        DlRing {
            buf: UnsafeCell::new(vec![0f32; 2 * cap].into_boxed_slice()),
            cap: cap as u64,
            st: Mutex::new(State {
                head: 0,
                cursors: delays.iter().map(|&d| -(d as i64)).collect(),
                delays: delays.iter().map(|&d| d as i64).collect(),
                down: vec![false; delays.len()],
            }),
            data: Condvar::new(),
            space: Condvar::new(),
        }
    }

    /// Reader r's delay: a cursor c is position c + delay of its UE's stream.
    pub fn delay(&self, r: usize) -> i64 {
        self.st.lock().unwrap().delays[r]
    }

    pub fn capacity(&self) -> usize {
        self.cap as usize
    }

    fn free_of(&self, st: &State) -> u64 {
        // a reader still in its delay has passed nothing: it pins position 0
        let tail = st.cursors.iter().map(|&c| c.max(0) as u64).min().unwrap_or(st.head);
        self.cap - (st.head - tail)
    }

    /// Writer: wait up to `timeout` for at least `min` free samples. Returns
    /// the free count (possibly < `min` on timeout).
    pub fn wait_space(&self, min: u64, timeout: Duration) -> u64 {
        let st = self.st.lock().unwrap();
        let (st, _) = self
            .space
            .wait_timeout_while(st, timeout, |st| self.free_of(st) < min)
            .unwrap();
        self.free_of(&st)
    }

    /// Samples the gNB has written so far (the DL stream position: the
    /// control socket's get_clock).
    pub fn head(&self) -> u64 {
        self.st.lock().unwrap().head
    }

    /// Writer: append `n` samples from raw cf32 bytes (`bytes.len() >= 8n`).
    /// The caller has seen `n <= free` from wait_space; only it moves head.
    pub fn write(&self, bytes: &[u8], n: usize) {
        debug_assert!(bytes.len() >= 8 * n);
        let head = self.st.lock().unwrap().head;
        let start = (head % self.cap) as usize;
        let first = n.min(self.cap as usize - start);
        unsafe {
            let base = (*self.buf.get()).as_mut_ptr() as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(8 * start), 8 * first);
            std::ptr::copy_nonoverlapping(bytes.as_ptr().add(8 * first), base, 8 * (n - first));
        }
        let mut st = self.st.lock().unwrap();
        st.head += n as u64;
        for r in 0..st.down.len() {
            if st.down[r] {
                st.drag(r);
            }
        }
        drop(st);
        self.data.notify_all();
    }

    /// Reader `r`, on its own thread: down (dragged from now on) or up.
    /// Up before a read, never during one.
    pub fn set_down(&self, r: usize, down: bool) {
        let mut st = self.st.lock().unwrap();
        st.down[r] = down;
        if down {
            st.drag(r);
        }
        drop(st);
        self.space.notify_one();
    }

    /// Reader `r`: wait up to `timeout` for anything to hand out. Returns
    /// (cursor, available); available is 0 on timeout.
    pub fn wait_data(&self, r: usize, timeout: Duration) -> (i64, u64) {
        let st = self.st.lock().unwrap();
        let (st, _) = self
            .data
            .wait_timeout_while(st, timeout, |st| st.head as i64 <= st.cursors[r])
            .unwrap();
        let c = st.cursors[r];
        (c, (st.head as i64 - c).max(0) as u64)
    }

    /// Reader: write `n` samples from stream position `from`, times `gain`,
    /// to `out` (8n bytes, any alignment). Positions < 0 are zeros. The
    /// caller saw them available in wait_data and has not advanced since.
    ///
    /// `gain` multiplies I and Q separately, so a gain of 1 is bit-exact.
    pub fn read_into(&self, from: i64, n: usize, gain: f32, out: *mut u8) {
        let out = out as *mut f32;
        let zeros = if from < 0 { ((-from) as usize).min(n) } else { 0 };
        unsafe {
            for k in 0..2 * zeros {
                out.add(k).write_unaligned(0.0);
            }
            let mut pos = (from + zeros as i64) as u64;
            let mut done = zeros;
            let buf = (*self.buf.get()).as_ptr();
            while done < n {
                let start = (pos % self.cap) as usize;
                let run = (n - done).min(self.cap as usize - start);
                let src = buf.add(2 * start);
                let dst = out.add(2 * done);
                if gain == 1.0 {
                    std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, 8 * run);
                } else {
                    for k in 0..2 * run {
                        dst.add(k).write_unaligned(*src.add(k) * gain);
                    }
                }
                done += run;
                pos += run as u64;
            }
        }
    }

    /// Reader `r` handed out `n` more samples.
    pub fn advance(&self, r: usize, n: u64) {
        let mut st = self.st.lock().unwrap();
        st.cursors[r] += n as i64;
        drop(st);
        self.space.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_millis(1);

    fn samples(from: u64, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(8 * n);
        for i in 0..n as u64 {
            v.extend_from_slice(&((from + i) as f32).to_le_bytes());
            v.extend_from_slice(&1f32.to_le_bytes());
        }
        v
    }

    fn read(ring: &DlRing, r: usize, n: usize, gain: f32) -> Vec<f32> {
        let (c, avail) = ring.wait_data(r, T);
        let n = n.min(avail as usize);
        let mut out = vec![0f32; 2 * n];
        ring.read_into(c, n, gain, out.as_mut_ptr() as *mut u8);
        ring.advance(r, n as u64);
        out
    }

    #[test]
    fn slowest_reader_holds_the_writer() {
        let ring = DlRing::new(8, &[0, 0]);
        assert_eq!(ring.wait_space(1, T), 8);
        ring.write(&samples(0, 8), 8);
        assert_eq!(ring.wait_space(1, T), 0);
        read(&ring, 0, 8, 1.0);
        assert_eq!(ring.wait_space(1, T), 0, "reader 1 has not moved");
        read(&ring, 1, 3, 1.0);
        assert_eq!(ring.wait_space(1, T), 3);
    }

    #[test]
    fn wraps_and_keeps_positions() {
        let ring = DlRing::new(8, &[0]);
        ring.write(&samples(0, 6), 6);
        assert_eq!(read(&ring, 0, 6, 1.0)[10], 5.0);
        ring.write(&samples(6, 6), 6); // crosses the end of the buffer
        let got = read(&ring, 0, 100, 1.0);
        let re: Vec<f32> = got.chunks(2).map(|c| c[0]).collect();
        assert_eq!(re, vec![6.0, 7.0, 8.0, 9.0, 10.0, 11.0]);
    }

    #[test]
    fn delay_reads_zeros_first_and_pins_the_tail() {
        // delay 3: three zeros, then the stream from position 0
        let ring = DlRing::new(8, &[3, 0]);
        ring.write(&samples(0, 4), 4);
        let got = read(&ring, 0, 5, 1.0);
        assert_eq!(got, vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        read(&ring, 1, 4, 1.0);
        // reader 0 is at stream position 2: positions 2.. still needed
        assert_eq!(ring.wait_space(1, T), 8 - 2);
    }

    #[test]
    fn gain_is_per_component() {
        let ring = DlRing::new(4, &[0]);
        ring.write(&samples(2, 1), 1);
        assert_eq!(read(&ring, 0, 1, 0.5), vec![1.0, 0.5]);
    }

    #[test]
    fn down_reader_is_dragged_and_rejoins_at_the_head() {
        let ring = DlRing::new(8, &[0, 2]);
        ring.write(&samples(0, 8), 8);
        read(&ring, 0, 8, 1.0);
        ring.set_down(1, true); // pinned at head - its delay 2
        assert_eq!(ring.wait_space(1, T), 6);
        ring.write(&samples(8, 6), 6);
        read(&ring, 0, 6, 1.0);
        assert_eq!(ring.wait_space(1, T), 6, "dragged along, not holding");
        ring.set_down(1, false);
        let re: Vec<f32> = read(&ring, 1, 100, 1.0).chunks(2).map(|c| c[0]).collect();
        assert_eq!(re, vec![12.0, 13.0], "up again 2 behind the head");
    }

    #[test]
    fn empty_read_times_out() {
        let ring = DlRing::new(4, &[0]);
        assert_eq!(ring.wait_data(0, T), (0, 0));
    }
}
