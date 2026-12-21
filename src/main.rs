// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// rf-channel: the virtual radio channel between a gNB and its UEs over ZMQ.
// The transparent path (DL ring, UL mixer, gains, delays), the channel
// (noise, control socket, rate log), and attach faults: legs go down on
// silence or a TCP close and come back up, spliced at the UE's anchor, with
// paced zero substitution. Interfaces: docs/CONTRACT.md.

mod config;
mod control;
mod fading;
mod gains;
mod legs;
mod noise;
mod pace;
mod probe;
mod pyfmt;
mod ratelog;
mod ring;
mod ulq;
mod watch;
mod zmq;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Set by the Dockerfile from a hash of the crate sources; scripts compare
/// it with the tree they expect.
pub const BUILD_ID: &str = match option_env!("BROKER_BUILD_ID") {
    Some(id) => id,
    None => "dev",
};

static STOP: AtomicBool = AtomicBool::new(false);

/// SIGTERM or SIGINT arrived: every thread sees it within one poll.
pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

extern "C" fn on_signal(_: std::ffi::c_int) {
    STOP.store(true, Ordering::Relaxed); // async-signal-safe: one store
}

extern "C" {
    fn signal(sig: std::ffi::c_int, handler: extern "C" fn(std::ffi::c_int)) -> usize;
}

fn main() {
    let cfg = match config::parse(&|k| std::env::var(k).ok()) {
        Ok(c) => c,
        Err(problems) => {
            for p in problems {
                eprintln!("error: {p}");
            }
            std::process::exit(1);
        }
    };
    println!("{}", cfg.banner());
    println!("zmq broker build: rs {BUILD_ID}");
    if let Some(line) = cfg.noise_line() {
        println!("{line}");
    }
    if let Some(base) = cfg.fading_seed {
        println!("zmq broker fading: seed base {base}");
    }
    if let Some(line) = cfg.clock_line() {
        println!("{line}");
    }

    // As PID 1 in its container, a process with no handler ignores SIGTERM
    // and `docker stop` waits out its timeout. Both stop every thread, and
    // the process exits 0.
    unsafe {
        signal(15, on_signal);
        signal(2, on_signal);
    }

    let n = cfg.n();
    probe::init(n);
    let delays: Vec<u64> = cfg.delays.iter().map(|&d| d as u64).collect();
    let ring = Arc::new(ring::DlRing::new(legs::DL_RING, &delays));
    let ulq = Arc::new(ulq::UlQueues::new(n, legs::UL_CAP, legs::UL_TARGET));
    let gains = Arc::new(gains::Gains::new(&cfg.gains_dl, &cfg.gains_ul));
    let fading = Arc::new(fading::Fading::new(n, cfg.srate, cfg.fading_seed.unwrap_or(cfg.noise_seed)));
    // Noise blocks exist only for a direction whose amplitude was > 0 at
    // start (set_noise on the other direction is refused).
    let amp = |a: f64| (a > 0.0).then(|| noise::Amplitude::new(a));
    let (amp_dl, amp_ul) = (amp(cfg.noise_dl), amp(cfg.noise_ul));
    let pool = cfg.noise_pool as usize;
    let slow = if cfg.throttle_sps > 0.0 { cfg.throttle_sps } else { 11.52e6 } / 2.0;
    let log = Arc::new(ratelog::RateLog::new(n, cfg.rate_log_s, slow));

    let mut threads = Vec::new();
    let spawn = |name: String, f: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new().name(name).spawn(f).expect("spawn")
    };
    for i in 0..n {
        let (bind, r, g, l) = (cfg.dl_binds[i].clone(), ring.clone(), gains.clone(), log.clone());
        let f = fading.clone();
        let (t, fail, retry) = (cfg.timeout_ms, cfg.fail_ms, cfg.retry_ms);
        let nz = amp_dl.clone().map(|a| noise::Noise::new(a, noise::seed(cfg.noise_seed, i as u64), pool));
        threads.push(spawn(
            format!("dl{}", i + 1),
            Box::new(move || legs::dl_leg(i, bind, t, fail, r, g, f, nz, l)),
        ));
        let (addr, q, l) = (cfg.ul_addrs[i].clone(), ulq.clone(), log.clone());
        let pacer = pace::ZeroPacer::new(cfg.ul_pace_sps, cfg.ul_burst_ms); // its splice pad
        threads.push(spawn(
            format!("ul{}", i + 1),
            Box::new(move || legs::ul_leg(i, addr, fail, retry, q, pacer, l)),
        ));
    }
    {
        let (bind, q, g, l) = (cfg.gnb_rx.clone(), ulq.clone(), gains.clone(), log.clone());
        let f = fading.clone();
        let nz = amp_ul.clone().map(|a| noise::Noise::new(a, noise::seed(cfg.noise_seed, noise::UL_LEG), pool));
        let pacer = pace::ZeroPacer::new(cfg.ul_pace_sps, cfg.ul_burst_ms);
        threads.push(spawn("ulmix".into(), Box::new(move || legs::ul_mixer(bind, q, g, f, nz, pacer, l))));
        let (addr, r, rate) = (cfg.gnb_tx.clone(), ring.clone(), cfg.throttle_sps);
        threads.push(spawn("dlpull".into(), Box::new(move || legs::dl_puller(addr, rate, r))));
    }
    if cfg.rate_log_s > 0.0 {
        let l = log.clone();
        threads.push(spawn("ratelog".into(), Box::new(move || l.run())));
    }
    if !cfg.ctrl_bind.is_empty() {
        let ch = control::Channel {
            n,
            gains: gains.clone(),
            fading: fading.clone(),
            noise_dl: cfg.noise_dl,
            noise_ul: cfg.noise_ul,
            amp_dl,
            amp_ul,
            log: log.clone(),
            dl: ring.clone(),
            k: cfg.k(),
            srate: cfg.srate,
        };
        let bind = cfg.ctrl_bind.clone();
        threads.push(spawn("control".into(), Box::new(move || control::serve(bind, ch))));
    }
    for t in threads {
        let _ = t.join();
    }
}
