// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The socket threads: one DL puller, one DL leg and one
// UL leg per UE, one UL mixer. Each owns its own zmq context (so its own
// libzmq I/O thread) and its one data socket.
//
// Blocking rule: a thread waits on one thing
// at a time, always with a timeout (so a stop is seen within POLL), and
// never holds samples while it waits for more: every reply is
// min(request, what is there now), sent as soon as there is anything.
//
// Faults: legs go
// down on silence or a TCP close and come back up, spliced at the UE's
// anchor (a UE that joins after the sum ran on zeros needs it to attach
// at all), and a dead process's queued DL requests dropped.

use crate::fading::Fading;
use crate::gains::Gains;
use crate::noise::Noise;
use crate::pace::ZeroPacer;
use crate::ratelog::RateLog;
use crate::ring::DlRing;
use crate::ulq::UlQueues;
use crate::watch::PeerWatch;
use crate::zmq::{self, Context, Message, Socket};
use std::sync::atomic::Ordering;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a waiting thread looks at the stop flag.
const POLL: Duration = Duration::from_millis(100);
const POLL_MS: i64 = 100;

/// DL fan-out ring, samples: kept shallow.
pub const DL_RING: usize = 1 << 16;
/// The DL puller asks the gNB for at most this much, and only once this
/// much is free, so a nearly full ring does not turn into tiny requests.
const DL_MAX_REQ: u64 = 1 << 15;
const DL_MIN_REQ: u64 = 1 << 12;
/// UL: a leg asks its UE for more while it holds under UL_TARGET / 2, up to
/// UL_TARGET (~0.7 ms at 23.04 MS/s: keep the queues short).
/// UL_CAP absorbs a reply larger than the request.
pub const UL_TARGET: usize = 1 << 14;
pub const UL_CAP: usize = 1 << 18;
/// "Whatever is available" (a request shorter than 4 bytes) is capped here.
const MAX_REPLY: u64 = 1 << 16;

fn die(what: &str, addr: &str, e: zmq::Error) -> ! {
    eprintln!("error: {what} {addr}: {e}");
    std::process::exit(1);
}

fn socket(ctx: &Context, kind: i32, what: &str, addr: &str) -> Socket {
    let s = ctx.socket(kind).unwrap_or_else(|e| die(what, addr, e));
    s.set_int(zmq::LINGER, 0).unwrap_or_else(|e| die(what, addr, e));
    s
}

/// Block until `s` is readable; None once stopping.
fn wait_readable(s: &Socket) -> Option<()> {
    loop {
        if crate::stopping() {
            return None;
        }
        match zmq::poll_in(&[s], POLL_MS) {
            Ok(r) if r[0] => return Some(()),
            Ok(_) => {}
            Err(e) if e.0 == zmq::EINTR => {}
            Err(e) => {
                eprintln!("error: zmq_poll: {e}");
                std::process::exit(1);
            }
        }
    }
}

/// Requested item count: a 4-byte LE int > 0, else "whatever is available"
/// (a peer may send a 1-byte request). The rule for both REP/ROUTER sides
/// (docs/CONTRACT.md, section 5).
fn request_size(body: &[u8]) -> u64 {
    if body.len() >= 4 {
        let req = i32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        if req > 0 {
            return (req as u64).min(MAX_REPLY);
        }
    }
    MAX_REPLY
}

/// DL_THROTTLE_SPS: a 50 ms token bucket on what enters the ring. Idle time
/// never banks more than one bucket, so a late gNB is not handed a sprint.
struct Bucket {
    rate: f64,
    size: f64,
    tokens: f64,
    last: Instant,
    /// probe: budget thrown away at the cap (samples), the rate deficit
    lost: f64,
}

impl Bucket {
    fn new(rate: f64) -> Self {
        let size = rate * 0.05;
        Bucket { rate, size, tokens: size, last: Instant::now(), lost: 0.0 }
    }
    /// Samples allowed now (u64::MAX when disabled).
    fn allow(&mut self) -> u64 {
        if self.rate <= 0.0 {
            return u64::MAX;
        }
        let now = Instant::now();
        let t = self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate;
        self.lost += (t - self.size).max(0.0);
        self.tokens = t.min(self.size);
        self.last = now;
        self.tokens as u64
    }
    fn take(&mut self, n: u64) {
        if self.rate > 0.0 {
            self.tokens -= n as f64;
        }
    }
    /// The smallest write while the bucket binds: 1 ms of samples (1 when
    /// disabled). Writing whatever trickled in since the last pass would make
    /// the puller dribble the ring in slices of a few hundred samples, and
    /// the UEs' replies with it, at a high CPU cost.
    fn grain(&self) -> u64 {
        if self.rate <= 0.0 {
            return 1;
        }
        ((self.rate * 0.001).ceil() as u64).max(1)
    }
    /// How long until `n` samples are allowed (call after allow()).
    fn wait_for(&self, n: u64) -> Duration {
        if self.rate <= 0.0 || self.tokens >= n as f64 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64((n as f64 - self.tokens) / self.rate)
    }
}

/// gNB TX -> DL ring. Strict REQ: one request in flight,
/// never resent; a reply larger than the ring's free space waits in `msg`.
pub fn dl_puller(addr: String, throttle_sps: f64, ring: Arc<DlRing>) {
    let ctx = Context::new();
    let s = socket(&ctx, zmq::REQ, "connect", &addr);
    s.connect(&addr).unwrap_or_else(|e| die("connect", &addr, e));
    let mut bucket = Bucket::new(throttle_sps);
    let mut msg = Message::new();
    let mut off = 0usize; // bytes of `msg` already in the ring
    let mut left = 0usize; // samples of `msg` not yet in the ring
    let mut pr = DlProbe::new();
    loop {
        if crate::stopping() {
            return;
        }
        pr.tick(&mut bucket);
        if left > 0 {
            // A whole grain of space and budget, or the message's tail.
            let want = (left as u64).min(bucket.grain());
            let t = Instant::now();
            let free = ring.wait_space(want, POLL);
            pr.space += t.elapsed();
            if free < want {
                continue;
            }
            let allow = bucket.allow();
            if allow < want {
                let t = Instant::now();
                std::thread::sleep(bucket.wait_for(want).min(POLL)); // out of budget
                pr.paced += t.elapsed();
                continue;
            }
            let n = (left as u64).min(free).min(allow) as usize;
            ring.write(&msg.data()[off..], n);
            bucket.take(n as u64);
            off += 8 * n;
            left -= n;
            continue;
        }
        let want = DL_MIN_REQ.min(ring.capacity() as u64);
        let t = Instant::now();
        let free = ring.wait_space(want, POLL);
        pr.space += t.elapsed();
        if free < want {
            continue;
        }
        let req = (free.min(DL_MAX_REQ) as i32).to_le_bytes();
        if let Err(e) = s.send(&req, 0) {
            die("send to", &addr, e);
        }
        let t = Instant::now();
        let got = wait_readable(&s)
            .and_then(|_| s.recv(&mut msg, 0).ok())
            .map(|len| {
                off = 0;
                left = len / 8; // a trailing partial sample is dropped
            });
        pr.gnb += t.elapsed();
        let _ = got;
    }
}

/// BROKER_PROBE=1, DL side: once a second, where the puller's time went.
/// `space` waiting for room in the DL ring (the UEs' side), `gnb` request to
/// reply (the gNB's side), `paced` sleeping for budget (healthy), `lost` the
/// budget the bucket threw away at its 50 ms cap (MS/s; the rate deficit).
struct DlProbe {
    on: bool,
    t0: Instant,
    space: Duration,
    gnb: Duration,
    paced: Duration,
}

impl DlProbe {
    fn new() -> Self {
        let on = std::env::var("BROKER_PROBE").map_or(false, |v| v == "1");
        DlProbe { on, t0: Instant::now(), space: Duration::ZERO, gnb: Duration::ZERO, paced: Duration::ZERO }
    }
    fn tick(&mut self, b: &mut Bucket) {
        if !self.on {
            return;
        }
        let el = self.t0.elapsed();
        if el < Duration::from_secs(1) {
            return;
        }
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        println!(
            "probe dl: lost {:.3} MS/s, space {:.0} ms, gnb {:.0} ms, paced {:.0} ms",
            b.lost / el.as_secs_f64() / 1e6,
            ms(self.space),
            ms(self.gnb),
            ms(self.paced)
        );
        b.lost = 0.0;
        *self = DlProbe { on: true, t0: Instant::now(), space: Duration::ZERO, gnb: Duration::ZERO, paced: Duration::ZERO };
    }
}

/// Poll `s` for one POLL slice: Some(readable), None once stopping.
fn poll_once(s: &Socket) -> Option<bool> {
    if crate::stopping() {
        return None;
    }
    match zmq::poll_in(&[s], POLL_MS) {
        Ok(r) => Some(r[0]),
        Err(e) if e.0 == zmq::EINTR => Some(false),
        Err(e) => {
            eprintln!("error: zmq_poll: {e}");
            std::process::exit(1);
        }
    }
}

/// DL ring -> UE i's RX. A ROUTER;
/// ROUTER_MANDATORY so a reply to a peer that is gone fails, and a failed
/// send is not a serve.
///
/// Faults: up from the start with UE_FAIL_MS of grace;
/// down when no request came for UE_FAIL_MS or the UE left (TCP close on
/// either leg), and a down leg is dragged along the ring (discarding); up
/// again on the next request served.
///
/// Splice anchor: it counts the samples
/// served to the UE's current process; on the first serve after a down,
/// the stream position of that process's local time 0 is the position
/// served minus that count. A leave or a forgotten clock restarts the count
/// (a new local 0); a stall keeps it, and the DL discarded meanwhile moves
/// the UE's 0 on, as it moves its RX clock.
pub fn dl_leg(
    i: usize,
    bind: String,
    timeout_ms: i64,
    fail_ms: i64,
    ring: Arc<DlRing>,
    gains: Arc<Gains>,
    fading: Arc<Fading>,
    mut noise: Option<Noise>,
    log: Arc<RateLog>,
) {
    let (label, me) = (format!("ue{}", i + 1), &log.legs[i]);
    let fail = Duration::from_millis(fail_ms.max(0) as u64);
    let ctx = Context::new();
    let s = socket(&ctx, zmq::ROUTER, "bind", &bind);
    let opts = [(zmq::ROUTER_MANDATORY, 1), (zmq::SNDTIMEO, timeout_ms as i32)];
    for (o, v) in opts {
        s.set_int(o, v).unwrap_or_else(|e| die("bind", &bind, e));
    }
    let mut watch = PeerWatch::new(&ctx, &s, zmq::EVENT_ACCEPTED)
        .unwrap_or_else(|e| die("monitor", &bind, e));
    s.bind(&bind).unwrap_or_else(|e| die("bind", &bind, e));
    let (mut alive, mut last_req, mut link_seen) = (true, Instant::now(), 0u64);
    let (mut proc_served, mut forget_seen, delay) = (0u64, 0u64, ring.delay(i));
    let mark = |alive: &mut bool, up: bool| {
        if up == *alive {
            return;
        }
        *alive = up;
        me.dl_up.store(up, Ordering::Relaxed);
        if !up {
            me.downs[1].fetch_add(1, Ordering::Relaxed);
            ring.set_down(i, true);
            *me.epoch.lock().unwrap() = None; // re-derived on the next serve
        }
        println!("{label} DL leg {}", if up { "UP" } else { "DOWN \u{2014} discarding" });
        if up {
            log.poke(&format!("{label} DL"));
        }
    };
    let (mut rid, mut empty, mut body) = (Message::new(), Message::new(), Message::new());
    // connection id -> the leave count when first seen. libzmq never reuses
    // an id, and a request from a connection first seen before the last
    // leave is its dead process's, still queued: served, it would count as
    // the new process's first reply and splice it one reply early.
    // Dropped unanswered.
    let mut rids: HashMap<Vec<u8>, u64> = HashMap::new();
    let mut pattern = fading.dl_pattern(i);
    let pl = crate::probe::leg(i);
    let mut served_at: Option<Instant> = None; // probe: the last reply sent
    macro_rules! check_left {
        () => {
            if watch.poll() {
                me.leave(&label, 1);
            }
            if me.left() != link_seen {
                link_seen = me.left();
                mark(&mut alive, false);
                proc_served = 0; // a new process: local 0 again
                *me.epoch.lock().unwrap() = None; // already down: still a new epoch
                // the last process's ids stay, to spot its queued requests
                rids.retain(|_, n| *n + 1 >= link_seen);
            }
        };
    }
    loop {
        check_left!();
        let f = me.forget_req.load(Ordering::Relaxed);
        if f != forget_seen {
            forget_seen = f;
            proc_served = 0; // the UL leg gave the clock up
            *me.epoch.lock().unwrap() = None;
        }
        match poll_once(&s) {
            None => return,
            Some(false) => {
                if alive && last_req.elapsed() > fail {
                    mark(&mut alive, false);
                }
                if !alive {
                    let (c, _) = ring.wait_data(i, Duration::ZERO);
                    gains.skip_dl(i, (c + delay) as u64);
                    fading.skip_dl(i, (c + delay) as u64);
                }
                continue;
            }
            Some(true) => {}
        }
        // a REQ's envelope is exactly id, empty, body, delivered whole
        if s.recv(&mut rid, 0).is_err() || s.recv(&mut empty, 0).is_err() || s.recv(&mut body, 0).is_err() {
            continue;
        }
        // again per request: a leave seen only after this request was read
        // would count it to the old process
        check_left!();
        if *rids.entry(rid.data().to_vec()).or_insert(link_seen) != link_seen {
            continue; // queued by a process now gone
        }
        let cap = request_size(body.data());
        let asked = Instant::now();
        if let (Some(p), Some(t)) = (pl, served_at.take()) {
            p.dlgap.add(asked - t);
        }
        if !alive {
            ring.set_down(i, false); // stop the drag before reading
        }
        let (from, avail) = loop {
            let (c, a) = ring.wait_data(i, POLL);
            if a > 0 {
                break (c, a);
            }
            if crate::stopping() {
                return;
            }
        };
        if let Some(p) = pl {
            p.dlwait.add(asked.elapsed());
        }
        let n = avail.min(cap) as usize;
        let mut reply = Message::with_size(8 * n);
        let mut done = 0;
        // at the receiver's position: a delayed UE hears sample `from` later
        let at = (from + delay) as u64;
        for (len, g) in gains.claim_dl(i, at, n) {
            let out = unsafe { reply.data_mut().add(8 * done) };
            ring.read_into(from + done as i64, len, g, out);
            done += len;
        }
        if let Some(curve) = fading.claim_dl(i, at, n, &mut pattern) {
            unsafe { curve.apply(at, reply.data_mut() as *mut f32, n) };
        }
        if let Some(nz) = noise.as_mut() {
            nz.add_into(reply.data_mut(), n);
        }
        let sent = s.send(rid.data(), zmq::SNDMORE).is_ok()
            && s.send(&[], zmq::SNDMORE).is_ok()
            && s.send_msg(&mut reply, 0).is_ok();
        if sent {
            if pl.is_some() {
                served_at = Some(Instant::now());
            }
            {
                let mut ep = me.epoch.lock().unwrap();
                if ep.is_none() {
                    *ep = Some((link_seen, forget_seen, from + delay - proc_served as i64));
                }
            }
            proc_served += n as u64;
            ring.advance(i, n as u64);
            me.dl_served.fetch_add(n as u64, Ordering::Relaxed);
            last_req = Instant::now();
            mark(&mut alive, true);
        } else if !alive {
            ring.set_down(i, true); // its process is gone: still down
        }
    }
}

/// A fresh REQ to UE i's TX, and its watch.
fn arm(ctx: &Context, addr: &str) -> (PeerWatch, Socket) {
    let s = socket(ctx, zmq::REQ, "connect", addr);
    let w = PeerWatch::new(ctx, &s, zmq::EVENT_CONNECTED).unwrap_or_else(|e| die("monitor", addr, e));
    s.connect(addr).unwrap_or_else(|e| die("connect", addr, e));
    (w, s)
}

/// UE i's TX -> its UL queue. Strict REQ: one request in flight, never
/// resent on the same socket.
///
/// Faults: up from the start with UE_FAIL_MS of grace.
/// Down when a request went unanswered for UE_FAIL_MS, or the UE left: the
/// mixer then stops waiting for it (zeros in its place), and every other
/// up leg gets a fresh UE_FAIL_MS (peer grace: in a lockstep radio the
/// mixer held them silent while this one was waited out).
/// While down, a fresh REQ every UE_RETRY_MS (a request can die with its
/// peer).
///
/// Splice (stream position is time): the first
/// reply after a down is held until the DL leg has anchored the UE's local
/// time 0, then UE TX sample j lands at exactly anchor + j. A leg that
/// stays up while its DL leg goes down and up follows the anchor the DL
/// re-derives. Samples the sum
/// already ran past are dropped while the leg is up and empty, which holds
/// the mixer (withhold, never zeros: emitting would move the position the
/// UE is chasing); a UE ahead of the sum is padded with zeros first, paced
/// when no other leg clocks the sum. Past 2^27 dropped samples it is a
/// wrong clock, not a join gap: given up (forget), and the leg goes down.
/// A stall (silence, no TCP close) keeps the UE's count; a retry re-arm,
/// which can lose a reply in flight, gives it up.
pub fn ul_leg(
    i: usize,
    addr: String,
    fail_ms: i64,
    retry_ms: i64,
    q: Arc<UlQueues>,
    mut pacer: ZeroPacer,
    log: Arc<RateLog>,
) {
    let (label, me) = (format!("ue{}", i + 1), &log.legs[i]);
    let fail = fail_ms.max(0) as u64 * 1_000_000;
    let retry = Duration::from_millis(retry_ms.max(0) as u64);
    let ctx = Context::new();
    let (mut watch, mut s) = arm(&ctx, &addr);
    let (mut alive, mut pending, mut last_arm, mut link_seen) = (true, false, Instant::now(), 0u64);
    let mut msg = Message::new();
    let mut off = 0usize;
    let mut left = 0usize;
    let mut stash = false; // `msg` is a new epoch's first reply, not yet anchored
    let mut sp = Splice::default();
    let mut forgets = 0u64;
    let zeros = vec![0u8; 8 * UL_TARGET];
    let low = q.target() / 2;
    let pl = crate::probe::leg(i);
    let mut asked: Option<Instant> = None; // probe: the pending request's send
    let down = |alive: &mut bool| {
        if !*alive {
            return;
        }
        *alive = false;
        me.ul_up.store(false, Ordering::Relaxed);
        me.downs[0].fetch_add(1, Ordering::Relaxed);
        q.set_down(i);
        let now = crate::ratelog::now_ns();
        for (j, p) in log.legs.iter().enumerate() {
            if j != i && p.ul_up.load(Ordering::Relaxed) {
                p.ul_last.fetch_max(now, Ordering::Relaxed);
            }
        }
        println!("{label} UL leg DOWN \u{2014} substituting zeros");
    };
    let forget = |sp: &mut Splice, forgets: &mut u64| {
        *sp = Splice::default();
        *forgets += 1;
        me.forget_req.store(*forgets, Ordering::Relaxed);
    };
    loop {
        if crate::stopping() {
            return;
        }
        if watch.poll() {
            me.leave(&label, 0);
        }
        if me.left() != link_seen {
            link_seen = me.left();
            down(&mut alive);
            (left, stash, sp) = (0, false, Splice::default()); // a new process
            drop(watch);
            (watch, s) = arm(&ctx, &addr); // the request died with the peer
            (pending, last_arm) = (false, Instant::now());
        }
        if stash {
            let ep = *me.epoch.lock().unwrap();
            match ep {
                Some((l, f, at)) if (l, f) == (link_seen, forgets) => {
                    sp.anchor = Some(at);
                    sp.land = q.join(i) as i64;
                    (stash, alive) = (false, true);
                    me.ul_up.store(true, Ordering::Relaxed);
                    println!("{label} UL leg UP");
                    log.poke(&format!("{label} UL"));
                }
                _ => {
                    std::thread::sleep(Duration::from_millis(1)); // its RX not served yet
                    continue;
                }
            }
        }
        if sp.pad > 0 {
            let (_, free) = q.wait_level(i, (UL_CAP - 1) as u64, POLL);
            let mut n = sp.pad.min(free).min(UL_TARGET as u64);
            if n == 0 {
                continue;
            }
            let clocked = log.legs.iter().enumerate().any(|(j, p)| j != i && p.ul_up.load(Ordering::Relaxed));
            if clocked {
                pacer.reset(); // a live leg clocks the sum
            } else {
                let (m, wait) = pacer.next(n, Instant::now());
                std::thread::sleep(wait);
                n = m;
            }
            q.write(i, &zeros, n as usize);
            sp.pad -= n;
            sp.land += n as i64;
            continue;
        }
        if left > 0 {
            if let Some(at) = sp.anchor {
                let gap = sp.land - (at + sp.ue_served as i64);
                if gap > 0 {
                    // the sum ran past these: drop them, withholding
                    let k = (gap as u64).min(left as u64);
                    (off, left) = (off + 8 * k as usize, left - k as usize);
                    sp.ue_served += k;
                    sp.dropped += k;
                    me.ul_dropped.fetch_add(k, Ordering::Relaxed);
                    if sp.dropped > 1 << 27 {
                        down(&mut alive);
                        left = 0;
                        forget(&mut sp, &mut forgets);
                        drop(watch);
                        (watch, s) = arm(&ctx, &addr);
                        (pending, last_arm) = (false, Instant::now());
                    }
                    continue;
                }
                if gap < 0 {
                    sp.pad = (-gap) as u64; // zeros owed first
                    me.ul_padded.fetch_add(sp.pad, Ordering::Relaxed);
                    continue;
                }
            }
            let (_, free) = q.wait_level(i, (UL_CAP - 1) as u64, POLL);
            let n = (left as u64).min(free) as usize;
            if n > 0 {
                q.write(i, &msg.data()[off..], n);
                off += 8 * n;
                left -= n;
                sp.ue_served += n as u64;
                sp.land += n as i64;
            }
            continue;
        }
        if !pending {
            let (held, _) = q.wait_level(i, low, POLL);
            if held > low {
                // not asking: the mixer is full, not the UE silent
                me.ul_last.fetch_max(crate::ratelog::now_ns(), Ordering::Relaxed);
                continue;
            }
            let req = ((q.target() - held.min(q.target())) as i32).max(1).to_le_bytes();
            match s.send(&req, zmq::DONTWAIT) {
                Ok(()) => {
                    pending = true;
                    asked = pl.map(|_| Instant::now());
                    me.ul_last.fetch_max(crate::ratelog::now_ns(), Ordering::Relaxed);
                }
                Err(e) if e.is_again() => {} // no connected peer yet
                Err(e) => die("send to", &addr, e),
            }
        }
        let got = match poll_once(&s) {
            None => return,
            Some(r) => pending && r,
        };
        if got {
            if let Ok(len) = s.recv(&mut msg, 0) {
                pending = false;
                if let (Some(p), Some(t)) = (pl, asked.take()) {
                    p.ul.add(t.elapsed());
                }
                me.ul_last.fetch_max(crate::ratelog::now_ns(), Ordering::Relaxed);
                off = 0;
                left = len / 8;
                me.ue_rx.fetch_add(left as u64, Ordering::Relaxed);
                stash = !alive; // a new epoch: anchor before using it
                if alive {
                    // the DL leg went down and up while this leg stayed up
                    // (when a UE is slow to ask for its DL in the
                    // start grace): the DL discarded meanwhile moved the
                    // UE's local 0. Follow it; the gap then pads or drops.
                    // A clean start derives 0, the start epoch's anchor.
                    if let Some((l, f, at)) = *me.epoch.lock().unwrap() {
                        if (l, f) == (link_seen, forgets) && sp.anchor.unwrap_or(0) != at {
                            println!("{label} UL re-anchored {:+} samples (DL epoch moved)", at - sp.anchor.unwrap_or(0));
                            sp.anchor = Some(at);
                        }
                    }
                }
            }
            continue;
        }
        if alive && crate::ratelog::now_ns().saturating_sub(me.ul_last.load(Ordering::Relaxed)) > fail {
            // a stall: keep the UE's count; its local 0 is re-derived by
            // the DL leg on its next serve
            down(&mut alive);
            sp = Splice { ue_served: sp.ue_served, kept: true, ..Splice::default() };
            *me.epoch.lock().unwrap() = None;
            last_arm = Instant::now(); // the retry clock starts now
        }
        if !alive && last_arm.elapsed() > retry {
            if sp.kept {
                forget(&mut sp, &mut forgets); // a reply in flight may be lost
            }
            drop(watch);
            (watch, s) = arm(&ctx, &addr);
            (pending, last_arm) = (false, Instant::now());
        }
    }
}

/// One epoch of a UL leg's splice.
#[derive(Default)]
struct Splice {
    anchor: Option<i64>, // the UE's local 0 on the sum; None = the start epoch
    land: i64,           // where the leg's next written sample lands
    ue_served: u64,      // UE samples taken (written or dropped) this epoch
    pad: u64,            // zeros owed before the next UE sample
    dropped: u64,        // this epoch's drain, capped at 2^27
    kept: bool,          // down by a stall, count kept
}

/// UL queues -> gNB RX. A REP: each request is answered
/// with min(request, what every up leg holds), once every up leg holds
/// something; with every leg down, paced zeros (pace.rs).
pub fn ul_mixer(
    bind: String,
    q: Arc<UlQueues>,
    gains: Arc<Gains>,
    fading: Arc<Fading>,
    mut noise: Option<Noise>,
    mut pacer: ZeroPacer,
    log: Arc<RateLog>,
) {
    let ctx = Context::new();
    let s = socket(&ctx, zmq::REP, "bind", &bind);
    s.bind(&bind).unwrap_or_else(|e| die("bind", &bind, e));
    let mut body = Message::new();
    let mut patterns: Vec<_> = (0..log.legs.len()).map(|i| fading.ul_pattern(i)).collect();
    let mut probe = Probe::new(log.legs.len());
    loop {
        if wait_readable(&s).is_none() {
            return;
        }
        if s.recv(&mut body, 0).is_err() {
            continue;
        }
        probe.got_request();
        let cap = request_size(body.data());
        let (n, up) = loop {
            match q.wait_all(POLL) {
                None => {
                    let (n, wait) = pacer.next(cap, Instant::now());
                    std::thread::sleep(wait);
                    gains.claim_ul(q.pos(), n as usize); // these positions are gone too
                    fading.skip_ul(q.pos(), n as usize);
                    q.release(n); // counted in the sum's position
                    break (n as usize, None);
                }
                Some((m, up)) if m > 0 => {
                    pacer.reset();
                    break (m.min(cap) as usize, Some(up));
                }
                Some(_) => q.release(0),
            }
            if crate::stopping() {
                return;
            }
        };
        probe.got_sum(n, q.held_by());
        let mut reply = Message::with_size(8 * n);
        match &up {
            Some(up) => {
                let at = q.pos();
                let curves = fading.claim_ul(at, n, &mut patterns);
                q.mix_into(n, up, &gains.claim_ul(at, n), &curves, reply.data_mut());
            }
            None => unsafe { std::ptr::write_bytes(reply.data_mut(), 0, 8 * n) },
        }
        if let Some(nz) = noise.as_mut() {
            nz.add_into(reply.data_mut(), n); // once, after the sum
        }
        if let Err(e) = s.send_msg(&mut reply, 0) {
            eprintln!("warning: UL reply to the gNB failed: {e}");
        }
        probe.replied();
        log.ul_sent.fetch_add(n as u64, Ordering::Relaxed);
        for (i, l) in log.legs.iter().enumerate() {
            l.ul_pos.fetch_add(n as u64, Ordering::Relaxed); // consumed either way
            if !up.as_ref().map_or(false, |u| u[i]) {
                l.ul_subst.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
    }
}

/// BROKER_PROBE=1: once a second, where the UL mixer's time went. `gnb` is
/// reply sent to the next request (the gNB's side of the loop), `wait` is
/// request to the sum being ready (the UEs' side), `held` counts per UE how
/// often the sum waited on it. Off, it costs a bool test per request.
struct Probe {
    on: bool,
    t0: Instant,
    mark: Instant,
    sent: Option<Instant>,
    reqs: u64,
    samples: u64,
    gnb: Duration,
    wait: Duration,
    held: Vec<u64>,
}

impl Probe {
    fn new(n: usize) -> Self {
        let now = Instant::now();
        let on = std::env::var("BROKER_PROBE").map_or(false, |v| v == "1");
        Probe { on, t0: now, mark: now, sent: None, reqs: 0, samples: 0,
                gnb: Duration::ZERO, wait: Duration::ZERO, held: vec![0; n] }
    }
    fn got_request(&mut self) {
        if !self.on { return; }
        let now = Instant::now();
        if let Some(t) = self.sent.take() { self.gnb += now - t; }
        self.mark = now;
        self.reqs += 1;
    }
    fn got_sum(&mut self, n: usize, held: u64) {
        if !self.on { return; }
        self.wait += self.mark.elapsed();
        self.samples += n as u64;
        for (i, h) in self.held.iter_mut().enumerate() {
            if held >> i & 1 == 1 { *h += 1; }
        }
    }
    fn replied(&mut self) {
        if !self.on { return; }
        let now = Instant::now();
        self.sent = Some(now);
        let el = now - self.t0;
        if el >= Duration::from_secs(1) {
            let held: Vec<String> =
                self.held.iter().enumerate().map(|(i, h)| format!("ue{} {h}", i + 1)).collect();
            println!(
                "probe: {:.2} MS/s, {} req, gnb {:.0} ms, wait {:.0} ms, held {}",
                self.samples as f64 / el.as_secs_f64() / 1e6,
                self.reqs,
                self.gnb.as_secs_f64() * 1e3,
                self.wait.as_secs_f64() * 1e3,
                held.join(", ")
            );
            for line in crate::probe::report() {
                println!("{line}");
            }
            *self = Probe { on: true, t0: now, mark: now, sent: Some(now), reqs: 0, samples: 0,
                            gnb: Duration::ZERO, wait: Duration::ZERO, held: vec![0; self.held.len()] };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_framing() {
        assert_eq!(request_size(&4096i32.to_le_bytes()), 4096);
        assert_eq!(request_size(&[0]), MAX_REPLY, "a 1-byte request");
        assert_eq!(request_size(&0i32.to_le_bytes()), MAX_REPLY);
        assert_eq!(request_size(&(-5i32).to_le_bytes()), MAX_REPLY);
        assert_eq!(request_size(&(1i32 << 30).to_le_bytes()), MAX_REPLY);
    }

    #[test]
    fn bucket_holds_at_most_50_ms() {
        let mut b = Bucket::new(1000.0);
        assert_eq!(b.allow(), 50);
        b.take(50);
        assert!(b.allow() < 5);
        b.last -= Duration::from_secs(10); // a long idle banks one bucket only
        assert_eq!(b.allow(), 50);
        assert_eq!(Bucket::new(0.0).allow(), u64::MAX);
    }

    #[test]
    fn bucket_grain_is_one_ms() {
        let mut b = Bucket::new(11.52e6);
        assert_eq!(b.grain(), 11520);
        assert_eq!(Bucket::new(0.0).grain(), 1, "disabled: no grain");
        let all = b.allow();
        b.take(all); // empty: a grain is ~1 ms away
        let w = b.wait_for(b.grain());
        assert!(w > Duration::from_micros(900) && w <= Duration::from_millis(1), "{w:?}");
        assert_eq!(Bucket::new(0.0).wait_for(5), Duration::ZERO);
    }
}
