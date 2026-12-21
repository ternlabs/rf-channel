// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// Environment and validation (docs/CONTRACT.md, sections 1-2): the
// variables, defaults and `error:` lines are a contract, exit 1. Pure: the
// environment comes in as a lookup function so tests need no process env.

use crate::pyfmt;

#[derive(Debug, Clone)]
pub struct Config {
    pub gnb_tx: String,
    pub gnb_rx: String,
    pub dl_binds: Vec<String>,
    pub ul_addrs: Vec<String>,
    pub timeout_ms: i64,
    pub throttle_sps: f64,
    pub ul_pace_sps: f64,
    pub ul_burst_ms: f64,
    pub fail_ms: i64,
    pub retry_ms: i64,
    pub rate_log_s: f64,
    pub delays: Vec<i64>,
    pub gains_dl: Vec<f64>,
    pub gains_ul: Vec<f64>,
    pub noise_dl: f64,
    pub noise_ul: f64,
    pub noise_pool: i64,
    /// NOISE_SEED: the base of every noise generator's seed (noise::seed);
    /// 0, the default: DL UE i has seed i, the UL 99
    pub noise_seed: u64,
    /// FADING_SEED: the base of the fading patterns' seeds; unset: noise_seed
    pub fading_seed: Option<u64>,
    pub ctrl_bind: String,
    /// SAMPLE_RATE: the gNB's sample rate; virtual time = DL samples / srate
    pub srate: f64,
    /// CLOCK_K: virtual seconds per wall second, when the clock sets the pace
    pub clock_k: Option<f64>,
}

impl Config {
    pub fn n(&self) -> usize {
        self.dl_binds.len()
    }

    /// The banner, byte for byte (scripts sed fields out of it).
    pub fn banner(&self) -> String {
        format!(
            "zmq broker up: DL {} -> {} (delays {}, gains {}, noise {}, throttle {} S/s), \
             UL {} (gains {}) -> sum -> {} (noise {}, substitution pace {} S/s in {} ms chunks), \
             ue leg fail/retry {}/{} ms, rejoin rate log {} s",
            self.gnb_tx,
            pyfmt::list_str(&self.dl_binds),
            pyfmt::list_i64(&self.delays),
            pyfmt::list_f64(&self.gains_dl),
            pyfmt::repr_f64(self.noise_dl),
            pyfmt::g(self.throttle_sps),
            pyfmt::list_str(&self.ul_addrs),
            pyfmt::list_f64(&self.gains_ul),
            self.gnb_rx,
            pyfmt::repr_f64(self.noise_ul),
            pyfmt::g(self.ul_pace_sps),
            pyfmt::g(self.ul_burst_ms),
            self.fail_ms,
            self.retry_ms,
            pyfmt::g(self.rate_log_s),
        )
    }

    /// The clock line, printed only when CLOCK_K is set (the banner is a
    /// contract and does not change).
    pub fn clock_line(&self) -> Option<String> {
        self.clock_k.map(|k| {
            format!(
                "zmq broker clock: K {} at {} S/s (DL throttle {} S/s, UL pace {} S/s)",
                pyfmt::g(k),
                pyfmt::g(self.srate),
                pyfmt::g(self.throttle_sps),
                pyfmt::g(self.ul_pace_sps),
            )
        })
    }

    /// The K that get_clock reports: CLOCK_K, else the DL throttle's own
    /// ratio, else None (DL throttle off: the gNB sets the pace).
    pub fn k(&self) -> Option<f64> {
        self.clock_k.or((self.throttle_sps > 0.0).then(|| self.throttle_sps / self.srate))
    }

    pub fn noise_line(&self) -> Option<String> {
        if self.noise_dl <= 0.0 && self.noise_ul <= 0.0 {
            return None;
        }
        let mut line = if self.noise_pool > 0 {
            format!("zmq broker noise: pool of {} samples per source", self.noise_pool)
        } else {
            "zmq broker noise: every sample drawn".to_string()
        };
        // only when set, so the default line does not change
        if self.noise_seed > 0 {
            line += &format!(", seed base {}", self.noise_seed);
        }
        Some(line)
    }
}

/// Outcome of parsing: either a config or the error lines to print (without
/// the `error: ` prefix), after which the process exits 1.
pub fn parse(get: &dyn Fn(&str) -> Option<String>) -> Result<Config, Vec<String>> {
    // A required variable missing stops at once, before any other check.
    let req = |name: &str| get(name).ok_or_else(|| vec![format!("{name} is required")]);
    let opt = |name: &str, default: &str| get(name).unwrap_or_else(|| default.to_string());
    let list = |s: &str| -> Vec<String> {
        s.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()).map(String::from).collect()
    };

    let gnb_tx = req("GNB_TX_ADDR")?;
    let gnb_rx = req("GNB_RX_BIND")?;
    let dl_binds = list(&req("UE_DL_BINDS")?);
    let ul_addrs = list(&req("UE_UL_ADDRS")?);

    // Garbage in a number is an `error:` line, and parsing goes on so every
    // such line is printed; then exit 1.
    let mut parse_errs = Vec::new();
    let mut int = |name: &str, default: &str| -> i64 {
        let v = opt(name, default);
        v.trim().parse::<i64>().unwrap_or_else(|_| {
            parse_errs.push(format!("{name} is not an integer: {}", pyfmt::repr_str(&v)));
            0
        })
    };
    let timeout_ms = int("ZMQ_TIMEOUT_MS", "100");
    let fail_ms = int("UE_FAIL_MS", "1000");
    let retry_ms = int("UE_RETRY_MS", "2000");
    let noise_pool = int("NOISE_POOL", "0");
    let noise_seed = int("NOISE_SEED", "0");
    let fading_seed = get("FADING_SEED").is_some().then(|| int("FADING_SEED", ""));
    let mut fl = |name: &str, default: &str| -> f64 {
        let v = opt(name, default);
        pyfloat(&v).unwrap_or_else(|| {
            parse_errs.push(format!("{name} is not a number: {}", pyfmt::repr_str(&v)));
            0.0
        })
    };
    let srate = fl("SAMPLE_RATE", "11.52e6");
    // CLOCK_K sets both paces (DL at K x srate, UL
    // substitution at K x srate / 2); naming a pace too is a config error.
    let clock_k = get("CLOCK_K").is_some().then(|| fl("CLOCK_K", ""));
    let paces_named: Vec<&str> =
        ["DL_THROTTLE_SPS", "UL_PACE_SPS"].into_iter().filter(|n| get(n).is_some()).collect();
    let (dl_default, ul_default) = match clock_k {
        Some(k) => (format!("{}", k * srate), format!("{}", k * srate / 2.0)),
        None => ("11.52e6".to_string(), "5.76e6".to_string()),
    };
    let throttle_sps = fl("DL_THROTTLE_SPS", &dl_default);
    // Independent of DL_THROTTLE_SPS on purpose: disabling the DL pacer for
    // a test must not silently leave the UL free-running.
    let ul_pace_sps = fl("UL_PACE_SPS", &ul_default);
    let ul_burst_ms = fl("UL_PACE_BURST_MS", "1.0");
    let rate_log_s = fl("REJOIN_RATE_LOG_S", "30");
    let noise_dl = fl("NOISE_AMPLITUDE_DL", "0.0");
    let noise_ul = fl("NOISE_AMPLITUDE_UL", "0.0");

    let n = dl_binds.len();
    let ones = vec!["1.0"; n].join(",");
    let zeros = vec!["0"; n].join(",");
    let mut delays = Vec::new();
    for d in list(&opt("UE_DL_DELAYS", &zeros)) {
        match d.parse::<i64>() {
            Ok(v) => delays.push(v),
            Err(_) => parse_errs.push(format!("UE_DL_DELAYS entry is not an integer: {}", pyfmt::repr_str(&d))),
        }
    }
    let mut floats = |name: &str| -> Vec<f64> {
        let mut out = Vec::new();
        for g in list(&opt(name, &ones)) {
            match pyfloat(&g) {
                Some(v) => out.push(v),
                None => parse_errs.push(format!("{name} entry is not a number: {}", pyfmt::repr_str(&g))),
            }
        }
        out
    };
    let gains_dl = floats("CHANNEL_GAINS_DL");
    let gains_ul = floats("CHANNEL_GAINS_UL");
    let ctrl_bind = opt("CHANNEL_CTRL_BIND", "");
    if !parse_errs.is_empty() {
        return Err(parse_errs);
    }

    let mut problems = Vec::new();
    if dl_binds.is_empty() {
        problems.push("UE_DL_BINDS is empty".to_string());
    }
    for (name, len) in [
        ("UE_UL_ADDRS", ul_addrs.len()),
        ("UE_DL_DELAYS", delays.len()),
        ("CHANNEL_GAINS_DL", gains_dl.len()),
        ("CHANNEL_GAINS_UL", gains_ul.len()),
    ] {
        if len != n {
            problems.push(format!("{name} has {len} entries but UE_DL_BINDS has {n}"));
        }
    }
    for gains in [&gains_dl, &gains_ul] {
        if !gains.iter().all(|g| valid_gain(*g)) {
            problems.push(format!("channel gains must be finite within [0, 1]: {}", pyfmt::list_f64(gains)));
        }
    }
    if noise_dl < 0.0 || noise_ul < 0.0 {
        problems.push("noise amplitudes must be >= 0".into());
    }
    if noise_pool < 0 {
        problems.push("NOISE_POOL must be >= 0".into());
    }
    if !(0..=crate::noise::SEED_BASE_MAX).contains(&noise_seed) {
        problems.push(format!("NOISE_SEED must be 0 to {}", crate::noise::SEED_BASE_MAX));
    }
    if fading_seed.is_some_and(|s| !(0..=crate::noise::SEED_BASE_MAX).contains(&s)) {
        problems.push(format!("FADING_SEED must be 0 to {}", crate::noise::SEED_BASE_MAX));
    }
    if timeout_ms <= 0 || fail_ms <= 0 || retry_ms <= 0 {
        problems.push("ZMQ_TIMEOUT_MS/UE_FAIL_MS/UE_RETRY_MS must be > 0".into());
    }
    if !throttle_sps.is_finite() || throttle_sps < 0.0 {
        problems.push("DL_THROTTLE_SPS must be >= 0 (0 disables)".into());
    }
    if !ul_pace_sps.is_finite() || ul_pace_sps < 0.0 {
        problems.push("UL_PACE_SPS must be >= 0 (0 disables)".into());
    }
    if !rate_log_s.is_finite() || rate_log_s < 0.0 {
        problems.push("REJOIN_RATE_LOG_S must be >= 0 (0 disables)".into());
    }
    if !ul_burst_ms.is_finite() || ul_burst_ms <= 0.0 {
        problems.push("UL_PACE_BURST_MS must be > 0".into());
    }
    if !srate.is_finite() || srate <= 0.0 {
        problems.push("SAMPLE_RATE must be > 0".into());
    }
    if let Some(k) = clock_k {
        if !k.is_finite() || k <= 0.0 {
            problems.push("CLOCK_K must be > 0".into());
        }
        if !paces_named.is_empty() {
            problems.push(format!("CLOCK_K sets the paces; do not also set {}", paces_named.join(" or ")));
        }
    }
    for addr in [&gnb_tx, &gnb_rx].into_iter().chain(dl_binds.iter()).chain(ul_addrs.iter()) {
        if !addr.starts_with("tcp://") {
            problems.push(format!("address {} does not start with tcp://", pyfmt::repr_str(addr)));
        }
    }
    // A delay is a cursor offset (ring.rs), so a negative one is refused.
    if delays.iter().any(|d| *d < 0) {
        problems.push(format!("UE_DL_DELAYS must be >= 0: {}", pyfmt::list_i64(&delays)));
    }
    if !problems.is_empty() {
        return Err(problems);
    }

    Ok(Config {
        gnb_tx, gnb_rx, dl_binds, ul_addrs, timeout_ms, throttle_sps, ul_pace_sps,
        ul_burst_ms, fail_ms, retry_ms, rate_log_s, delays, gains_dl, gains_ul,
        noise_dl, noise_ul, noise_pool, noise_seed: noise_seed as u64,
        fading_seed: fading_seed.map(|s| s as u64), ctrl_bind, srate, clock_k,
    })
}

pub fn valid_gain(g: f64) -> bool {
    g.is_finite() && (0.0..=1.0).contains(&g)
}

/// Python float(): surrounding whitespace allowed, `inf`/`nan` in any case,
/// underscores between digits.
pub fn pyfloat(s: &str) -> Option<f64> {
    let t = s.trim().replace('_', "");
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok() // accepts inf/infinity/nan in any case
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> Result<Config, Vec<String>> {
        let mut m: HashMap<String, String> = [
            ("GNB_TX_ADDR", "tcp://127.0.0.1:12000"),
            ("GNB_RX_BIND", "tcp://127.0.0.1:12001"),
            ("UE_DL_BINDS", "tcp://127.0.0.1:12101,tcp://127.0.0.1:12102"),
            ("UE_UL_ADDRS", "tcp://127.0.0.1:13001,tcp://127.0.0.1:13002"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        for (k, v) in pairs {
            if v.is_empty() && *k != "CHANNEL_CTRL_BIND" {
                m.remove(*k);
            } else {
                m.insert(k.to_string(), v.to_string());
            }
        }
        parse(&|k| m.get(k).cloned())
    }

    #[test]
    fn defaults() {
        let c = env(&[]).unwrap();
        assert_eq!(c.n(), 2);
        assert_eq!(c.delays, vec![0, 0]);
        assert_eq!(c.gains_dl, vec![1.0, 1.0]);
        assert_eq!(c.timeout_ms, 100);
        assert_eq!(c.ul_pace_sps, 5.76e6);
        assert_eq!(c.noise_pool, 0);
        assert!(c.noise_line().is_none());
    }

    #[test]
    fn banner_is_the_contract() {
        // the banner for the test env (+ UE_FAIL_MS), as scripts parse it
        let c = env(&[("UE_FAIL_MS", "60000")]).unwrap();
        assert_eq!(
            c.banner(),
            "zmq broker up: DL tcp://127.0.0.1:12000 -> ['tcp://127.0.0.1:12101', \
             'tcp://127.0.0.1:12102'] (delays [0, 0], gains [1.0, 1.0], noise 0.0, \
             throttle 1.152e+07 S/s), UL ['tcp://127.0.0.1:13001', 'tcp://127.0.0.1:13002'] \
             (gains [1.0, 1.0]) -> sum -> tcp://127.0.0.1:12001 (noise 0.0, substitution \
             pace 5.76e+06 S/s in 1 ms chunks), ue leg fail/retry 60000/2000 ms, rejoin \
             rate log 30 s"
        );
    }

    #[test]
    fn list_length_mismatch_line() {
        let e = env(&[("CHANNEL_GAINS_DL", "0.5")]).unwrap_err();
        assert_eq!(e, vec!["CHANNEL_GAINS_DL has 1 entries but UE_DL_BINDS has 2"]);
    }

    #[test]
    fn required_stops_first() {
        let e = env(&[("GNB_RX_BIND", ""), ("UE_DL_BINDS", "")]).unwrap_err();
        assert_eq!(e, vec!["GNB_RX_BIND is required"]);
    }

    #[test]
    fn problems_in_contract_order() {
        let e = env(&[
            ("CHANNEL_GAINS_UL", "1.5,1.0"),
            ("NOISE_AMPLITUDE_DL", "-1"),
            ("UE_FAIL_MS", "0"),
            ("DL_THROTTLE_SPS", "inf"),
            ("UL_PACE_BURST_MS", "0"),
            ("GNB_TX_ADDR", "ipc:///x"),
        ])
        .unwrap_err();
        assert_eq!(
            e,
            vec![
                "channel gains must be finite within [0, 1]: [1.5, 1.0]",
                "noise amplitudes must be >= 0",
                "ZMQ_TIMEOUT_MS/UE_FAIL_MS/UE_RETRY_MS must be > 0",
                "DL_THROTTLE_SPS must be >= 0 (0 disables)",
                "UL_PACE_BURST_MS must be > 0",
                "address 'ipc:///x' does not start with tcp://",
            ]
        );
    }

    #[test]
    fn empty_binds() {
        let e = env(&[("UE_DL_BINDS", " , ")]).unwrap_err();
        assert_eq!(e[0], "UE_DL_BINDS is empty");
    }

    #[test]
    fn nan_gain_rejected() {
        let e = env(&[("CHANNEL_GAINS_DL", "nan,1")]).unwrap_err();
        assert_eq!(e, vec!["channel gains must be finite within [0, 1]: [nan, 1.0]"]);
    }

    #[test]
    fn noise_line() {
        let c = env(&[("NOISE_AMPLITUDE_DL", "0.1"), ("NOISE_POOL", "1048576")]).unwrap();
        assert_eq!(c.noise_line().unwrap(), "zmq broker noise: pool of 1048576 samples per source");
        assert_eq!(c.noise_seed, 0);
        let c = env(&[("NOISE_AMPLITUDE_UL", "0.1"), ("NOISE_SEED", "7")]).unwrap();
        assert_eq!(c.noise_line().unwrap(), "zmq broker noise: every sample drawn, seed base 7");
    }

    #[test]
    fn fading_seed_is_the_noise_seed_unless_set() {
        assert_eq!(env(&[("NOISE_SEED", "7")]).unwrap().fading_seed, None);
        assert_eq!(env(&[("FADING_SEED", "0")]).unwrap().fading_seed, Some(0));
        assert_eq!(env(&[("FADING_SEED", "-1")]).unwrap_err(), vec!["FADING_SEED must be 0 to 999999999"]);
        assert_eq!(env(&[("FADING_SEED", "x")]).unwrap_err(), vec!["FADING_SEED is not an integer: 'x'"]);
    }

    #[test]
    fn noise_seed_errors() {
        assert_eq!(env(&[("NOISE_SEED", "-1")]).unwrap_err(), vec!["NOISE_SEED must be 0 to 999999999"]);
        assert_eq!(env(&[("NOISE_SEED", "1000000000")]).unwrap_err(), vec!["NOISE_SEED must be 0 to 999999999"]);
        assert_eq!(env(&[("NOISE_SEED", "x")]).unwrap_err(), vec!["NOISE_SEED is not an integer: 'x'"]);
    }

    #[test]
    fn clock_k_sets_both_paces() {
        let c = env(&[("CLOCK_K", "0.5")]).unwrap();
        assert_eq!(c.throttle_sps, 5.76e6);
        assert_eq!(c.ul_pace_sps, 2.88e6);
        assert_eq!(c.k(), Some(0.5));
        assert_eq!(
            c.clock_line().unwrap(),
            "zmq broker clock: K 0.5 at 1.152e+07 S/s (DL throttle 5.76e+06 S/s, UL pace 2.88e+06 S/s)"
        );
        let c = env(&[("CLOCK_K", "1"), ("SAMPLE_RATE", "23.04e6")]).unwrap();
        assert_eq!((c.throttle_sps, c.ul_pace_sps), (23.04e6, 11.52e6));
    }

    #[test]
    fn without_clock_k_nothing_changes() {
        let c = env(&[]).unwrap();
        assert_eq!((c.throttle_sps, c.ul_pace_sps, c.srate), (11.52e6, 5.76e6, 11.52e6));
        assert!(c.clock_line().is_none());
        assert_eq!(c.k(), Some(1.0));
        let c = env(&[("DL_THROTTLE_SPS", "0")]).unwrap();
        assert_eq!(c.k(), None);
    }

    #[test]
    fn clock_k_errors() {
        let e = env(&[("CLOCK_K", "0.5"), ("DL_THROTTLE_SPS", "5.76e6")]).unwrap_err();
        assert_eq!(e, vec!["CLOCK_K sets the paces; do not also set DL_THROTTLE_SPS"]);
        let e = env(&[("CLOCK_K", "0"), ("UL_PACE_SPS", "1"), ("DL_THROTTLE_SPS", "1")]).unwrap_err();
        assert_eq!(
            e,
            vec![
                "CLOCK_K must be > 0",
                "CLOCK_K sets the paces; do not also set DL_THROTTLE_SPS or UL_PACE_SPS",
            ]
        );
        assert_eq!(env(&[("CLOCK_K", "x")]).unwrap_err(), vec!["CLOCK_K is not a number: 'x'"]);
        assert_eq!(env(&[("SAMPLE_RATE", "-1")]).unwrap_err(), vec!["SAMPLE_RATE must be > 0"]);
    }

    #[test]
    fn pyfloat_forms() {
        assert_eq!(pyfloat(" 11.52e6 "), Some(11.52e6));
        assert_eq!(pyfloat("1_000"), Some(1000.0));
        assert!(pyfloat("NaN").unwrap().is_nan());
        assert_eq!(pyfloat(""), None);
        assert_eq!(pyfloat("x"), None);
    }
}
