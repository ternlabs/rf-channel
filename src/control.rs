// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// The channel control socket: a REP on CHANNEL_CTRL_BIND taking get_state,
// get_clock, set_gains, set_fading, set_noise as JSON. A contract (docs/CONTRACT.md,
// section 4): control tools speak it, so the replies are in the format of
// Python's json.dumps, key order, float repr and error strings included,
// and an error that embeds the request quotes it in Python repr format.
// NaN and Infinity are "bad json".

use crate::fading::{Fading, Motion, MAX_DOPPLER_HZ, MAX_K_DB};
use crate::gains::Gains;
use crate::noise::Amplitude;
use crate::pyfmt;
use crate::ring::DlRing;
use crate::zmq::{self, Context, Message};
use serde_json::Value;
use crate::ratelog::{LegStats, RateLog};
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub struct Channel {
    pub n: usize,
    pub gains: Arc<Gains>,
    pub fading: Arc<Fading>,
    pub noise_dl: f64,
    pub noise_ul: f64,
    /// None: NOISE_AMPLITUDE_<DIR> was 0 at start, no noise blocks
    pub amp_dl: Option<Arc<Amplitude>>,
    pub amp_ul: Option<Arc<Amplitude>>,
    /// leg state and counters
    pub log: Arc<RateLog>,
    /// the DL ring: its head is get_clock's stream position
    pub dl: Arc<DlRing>,
    /// virtual seconds per wall second (None: DL throttle off)
    pub k: Option<f64>,
    /// samples per virtual second
    pub srate: f64,
}

/// Virtual time in ns, rounded down: exact integer maths when the sample
/// rate is a whole number (11.52e6 is), so a tick grid stays exact.
pub fn vt_ns(samples: u64, srate: f64) -> u64 {
    if srate.fract() == 0.0 && srate >= 1.0 && srate < 1.8e19 {
        (samples as u128 * 1_000_000_000 / srate as u128) as u64
    } else {
        (samples as f64 / srate * 1e9).floor() as u64
    }
}

/// Python's repr of a parsed JSON value (str() of a list uses it too).
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => match n.as_i64().map(|i| i.to_string()).or(n.as_u64().map(|u| u.to_string())) {
            Some(s) => s,
            None => pyfmt::repr_f64(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => pyfmt::repr_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", pyfmt::repr_str(k), py_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// A value in Python str() format.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => py_repr(v),
    }
}

fn py_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// A number or a boolean (true is 1, false is 0) as a float.
fn py_number(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// json.dumps of a string: ensure_ascii, its escapes.
fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut b = [0u16; 2];
                for u in c.encode_utf16(&mut b) {
                    o.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn json_floats(v: &[f64]) -> String {
    format!("[{}]", v.iter().map(|&x| pyfmt::repr_f64(x)).collect::<Vec<_>>().join(", "))
}

fn json_list<T: ToString>(v: &[T]) -> String {
    format!("[{}]", v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))
}

fn error(e: &str) -> String {
    format!("{{\"ok\": false, \"error\": {}}}", json_str(e))
}

fn position(at: &Value) -> Result<u64, String> {
    at.as_u64().ok_or_else(|| format!("at must be a sample position, an integer >= 0: {}", py_str(at)))
}

impl Channel {
    /// get_clock: the gNB's DL stream position,
    /// samples taken from the gNB so far, and the wall time of the read
    /// (time.time()), so a caller can pair stream time with wall time.
    /// `samples` and `wall` keep their names and places (scripts parse
    /// them). Then `k` (null when the DL throttle is off), `srate`,
    /// `vt_ns` = samples / srate in ns rounded down (the virtual clock),
    /// `ul_samples` sent to the gNB, and `dl_served` per UE leg; for the
    /// watcher, `ue_ul_downs` and `ue_dl_downs`, the times each leg
    /// went down.
    fn ok_clock(&self) -> String {
        let samples = self.dl.head();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let k = self.k.map_or("null".to_string(), pyfmt::repr_f64);
        let ul = self.log.ul_sent.load(Ordering::Relaxed);
        let served =
            json_list(&self.log.legs.iter().map(|l| l.dl_served.load(Ordering::Relaxed)).collect::<Vec<_>>());
        let downs = |leg: usize| {
            json_list(&self.log.legs.iter().map(|l| l.downs[leg].load(Ordering::Relaxed)).collect::<Vec<_>>())
        };
        let (ul_downs, dl_downs) = (downs(0), downs(1));
        format!(
            "{{\"ok\": true, \"samples\": {samples}, \"wall\": {}, \"k\": {k}, \"srate\": {}, \
             \"vt_ns\": {}, \"ul_samples\": {ul}, \"dl_served\": {served}, \
             \"ue_ul_downs\": {ul_downs}, \"ue_dl_downs\": {dl_downs}}}",
            pyfmt::repr_f64(wall),
            pyfmt::repr_f64(self.srate),
            vt_ns(samples, self.srate),
        )
    }

    fn ok_state(&self) -> String {
        let legs = &self.log.legs;
        let flag = |f: fn(&LegStats) -> bool| {
            json_list(&legs.iter().map(|l| if f(l) { "true" } else { "false" }).collect::<Vec<_>>())
        };
        let ul_up = flag(|l| l.ul_up.load(Ordering::Relaxed));
        let dl_up = flag(|l| l.dl_up.load(Ordering::Relaxed));
        let subst = json_list(&legs.iter().map(|l| l.ul_subst.load(Ordering::Relaxed)).collect::<Vec<_>>());
        let dropped = json_list(&legs.iter().map(|l| l.ul_dropped.load(Ordering::Relaxed)).collect::<Vec<_>>());
        let padded = json_list(&legs.iter().map(|l| l.ul_padded.load(Ordering::Relaxed)).collect::<Vec<_>>());
        let served = json_list(&legs.iter().map(|l| l.dl_served.load(Ordering::Relaxed)).collect::<Vec<_>>());
        let (gains_dl, gains_ul) = self.gains.in_force();
        format!(
            "{{\"ok\": true, \"n_ues\": {}, \"gains_dl\": {}, \"gains_ul\": {}, \
             \"noise_dl\": {}, \"noise_ul\": {}, \"noise_blocks_dl\": {}, \
             \"noise_blocks_ul\": {}, \"ue_ul_up\": {ul_up}, \"ue_dl_up\": {dl_up}, \
             \"ue_ul_dropped\": {dropped}, \"ue_ul_padded\": {padded}, \
             \"ue_ul_substituted\": {subst}, \"ue_dl_served\": {served}}}",
            self.n,
            json_floats(&gains_dl),
            json_floats(&gains_ul),
            pyfmt::repr_f64(self.noise_dl),
            pyfmt::repr_f64(self.noise_ul),
            self.amp_dl.is_some(),
            self.amp_ul.is_some(),
        )
    }

    fn parse_gains(&self, dir: &str, v: &Value) -> Result<Vec<f64>, String> {
        let len = match v {
            Value::Array(a) => a.len(),
            Value::String(s) => s.chars().count(),
            Value::Object(o) => o.len(),
            _ => {
                return Err(format!(
                    "TypeError(\"object of type '{}' has no len()\")",
                    py_type(v)
                ))
            }
        };
        if len != self.n {
            return Err(format!("{dir} expects {} gains, got {len}", self.n));
        }
        let gains: Option<Vec<f64>> = match v {
            Value::Array(a) => a
                .iter()
                .map(|g| py_number(g).filter(|g| g.is_finite() && (0.0..=1.0).contains(g)))
                .collect(),
            _ => None, // a str's chars or a dict's keys are never gains
        };
        gains.ok_or_else(|| format!("{dir} gains must be finite and within [0, 1]: {}", py_str(v)))
    }

    fn set_gains(&mut self, dir: &str, v: &Value) -> Result<(), String> {
        let gains = self.parse_gains(dir, v)?;
        if dir == "dl" {
            self.gains.set_dl(&gains);
        } else {
            self.gains.set_ul(&gains);
        }
        Ok(())
    }

    /// set_gains with "at": both directions from that sample on, or an
    /// error and nothing changed.
    fn set_gains_at(&self, at: &Value, dl: Option<&Value>, ul: Option<&Value>) -> Result<(), String> {
        let n = position(at)?;
        let dl = dl.map(|v| self.parse_gains("dl", v)).transpose()?;
        let ul = ul.map(|v| self.parse_gains("ul", v)).transpose()?;
        self.gains.set_at(n, dl.as_deref(), ul.as_deref())
    }

    /// A list with one entry per UE, each null or a number `ok` takes.
    fn parse_nullable(&self, name: &str, what: &str, v: &Value, ok: fn(f64) -> bool) -> Result<Vec<Option<f64>>, String> {
        let bad = || format!("{name} must be a list of {} entries, each null or {what}: {}", self.n, py_str(v));
        let list = v.as_array().filter(|a| a.len() == self.n).ok_or_else(bad)?;
        list.iter()
            .map(|x| match x {
                Value::Null => Ok(None),
                _ => x.as_f64().filter(|x| ok(*x)).map(Some).ok_or_else(bad),
            })
            .collect()
    }

    /// set_fading: every leg named gets its new motion, or an error and
    /// nothing changed. The sample it holds from is returned.
    fn set_fading(&self, req: &serde_json::Map<String, Value>) -> Result<u64, String> {
        let at = position(req.get("at").unwrap_or(&Value::Null))?;
        let k_db = match req.get("k_db") {
            Some(v) => {
                let what = format!("a number from -{MAX_K_DB} to {MAX_K_DB}");
                self.parse_nullable("k_db", &what, v, |x| x.abs() <= MAX_K_DB)?
            }
            None => vec![None; self.n],
        };
        let motions = |dir: &str| -> Result<Option<Vec<Option<Motion>>>, String> {
            let Some(v) = req.get(dir) else { return Ok(None) };
            let what = format!("a Doppler from 0 to {MAX_DOPPLER_HZ} Hz");
            let hz = self.parse_nullable(dir, &what, v, |x| (0.0..=MAX_DOPPLER_HZ).contains(&x))?;
            let pair = |(hz, &k_db): (Option<f64>, &Option<f64>)| hz.map(|doppler_hz| Motion { doppler_hz, k_db });
            Ok(Some(hz.into_iter().zip(&k_db).map(pair).collect()))
        };
        let (dl, ul) = (motions("dl")?, motions("ul")?);
        if dl.is_none() && ul.is_none() {
            return Err("set_fading needs dl or ul".into());
        }
        self.fading.set_at(at, dl.as_deref(), ul.as_deref())
    }

    fn set_noise(&mut self, dir: &str, v: &Value) -> Result<(), String> {
        let a = py_number(v)
            .filter(|a| a.is_finite() && *a >= 0.0)
            .ok_or_else(|| format!("{dir} noise amplitude must be finite and >= 0"))?;
        let amp = if dir == "dl" { &self.amp_dl } else { &self.amp_ul };
        let Some(amp) = amp else {
            return Err(format!(
                "{dir} noise blocks not instantiated (NOISE_AMPLITUDE_{} was 0 at start)",
                dir.to_uppercase()
            ));
        };
        amp.set(a);
        if dir == "dl" {
            self.noise_dl = a;
        } else {
            self.noise_ul = a;
        }
        Ok(())
    }

    /// One request's reply.
    pub fn handle(&mut self, raw: &[u8]) -> String {
        let req: Value = match serde_json::from_slice(raw) {
            Ok(v) => v,
            Err(_) => return error("bad json"),
        };
        let empty = serde_json::Map::new();
        let req = req.as_object().unwrap_or(&empty);
        let cmd = req.get("cmd").cloned().unwrap_or(Value::Null);
        let setter: fn(&mut Self, &str, &Value) -> Result<(), String> = match cmd.as_str() {
            Some("get_state") => return self.ok_state(),
            Some("get_clock") => return self.ok_clock(),
            Some("set_fading") => {
                return match self.set_fading(req) {
                    Ok(from) => format!("{{\"ok\": true, \"at\": {from}}}"),
                    Err(e) => error(&e),
                }
            }
            Some("set_gains") => Self::set_gains,
            Some("set_noise") => Self::set_noise,
            _ => return error(&format!("unknown cmd {}", py_repr(&cmd))),
        };
        if let (Some("set_gains"), Some(at)) = (cmd.as_str(), req.get("at")) {
            return match self.set_gains_at(at, req.get("dl"), req.get("ul")) {
                Ok(()) => self.ok_state(),
                Err(e) => error(&e),
            };
        }
        for dir in ["dl", "ul"] {
            if let Some(v) = req.get(dir) {
                if let Err(e) = setter(self, dir, v) {
                    return error(&e);
                }
            }
        }
        self.ok_state()
    }
}

pub fn serve(bind: String, mut ch: Channel) {
    let ctx = Context::new();
    let s = ctx.socket(zmq::REP).expect("control socket");
    if let Err(e) = s.bind(&bind) {
        eprintln!("error: control bind {bind}: {e}");
        std::process::exit(1);
    }
    println!("channel control listening on {bind}");
    let mut msg = Message::new();
    loop {
        if crate::stopping() {
            return;
        }
        if !matches!(zmq::poll_in(&[&s], 100), Ok(r) if r[0]) {
            continue;
        }
        if s.recv(&mut msg, 0).is_err() {
            continue;
        }
        let reply = ch.handle(msg.data());
        let _ = s.send(reply.as_bytes(), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(noise_dl: bool) -> Channel {
        Channel {
            n: 2,
            gains: Arc::new(Gains::new(&[1.0, 1.0], &[0.5, 0.25])),
            fading: Arc::new(Fading::new(2, 11.52e6, 0)),
            noise_dl: if noise_dl { 0.1 } else { 0.0 },
            noise_ul: 0.0,
            amp_dl: noise_dl.then(|| Amplitude::new(0.1)),
            amp_ul: None,
            log: Arc::new(RateLog::new(2, 0.0, 1.0)),
            dl: Arc::new(DlRing::new(64, &[0, 0])),
            k: Some(0.5),
            srate: 11.52e6,
        }
    }

    // The strings below are in Python 3 json.dumps format, for two UEs
    // (docs/CONTRACT.md, section 4).
    #[test]
    fn get_state_bytes() {
        assert_eq!(
            ch(false).handle(br#"{"cmd": "get_state"}"#),
            "{\"ok\": true, \"n_ues\": 2, \"gains_dl\": [1.0, 1.0], \"gains_ul\": [0.5, 0.25], \
             \"noise_dl\": 0.0, \"noise_ul\": 0.0, \"noise_blocks_dl\": false, \
             \"noise_blocks_ul\": false, \"ue_ul_up\": [true, true], \"ue_dl_up\": [true, true], \
             \"ue_ul_dropped\": [0, 0], \"ue_ul_padded\": [0, 0], \"ue_ul_substituted\": [0, 0], \
             \"ue_dl_served\": [0, 0]}"
        );
    }

    #[test]
    fn get_clock_reports_the_dl_position_and_wall() {
        let mut c = ch(false);
        let r = c.handle(br#"{"cmd": "get_clock"}"#);
        assert!(r.starts_with("{\"ok\": true, \"samples\": 0, \"wall\": "), "{r}");
        c.dl.write(&[0u8; 8 * 10], 10);
        let r = c.handle(br#"{"cmd": "get_clock"}"#);
        assert!(r.starts_with("{\"ok\": true, \"samples\": 10, \"wall\": "), "{r}");
        let v: Value = serde_json::from_str(&r).unwrap();
        assert!(v["wall"].as_f64().unwrap() > 1.7e9, "{r}");
        assert!(
            r.ends_with(", \"k\": 0.5, \"srate\": 11520000.0, \"vt_ns\": 868, \
                         \"ul_samples\": 0, \"dl_served\": [0, 0], \
                         \"ue_ul_downs\": [0, 0], \"ue_dl_downs\": [0, 0]}"),
            "{r}"
        );
        c.log.legs[1].downs[0].fetch_add(2, Ordering::Relaxed);
        c.log.legs[0].downs[1].fetch_add(1, Ordering::Relaxed);
        assert!(c.handle(br#"{"cmd": "get_clock"}"#)
            .ends_with("\"ue_ul_downs\": [0, 2], \"ue_dl_downs\": [1, 0]}"));
        c.k = None;
        assert!(c.handle(br#"{"cmd": "get_clock"}"#).contains("\"k\": null,"));
    }

    #[test]
    fn vt_ns_is_exact_on_the_slot_grid() {
        // one slot at 15 kHz SCS is 1 ms = 11 520 samples (TS 38.211 4.3)
        assert_eq!(vt_ns(11_520, 11.52e6), 1_000_000);
        assert_eq!(vt_ns(11_519, 11.52e6), 999_913);
        // a day of samples, still exact
        let day = 11_520_000u64 * 86_400;
        assert_eq!(vt_ns(day, 11.52e6), 86_400 * 1_000_000_000);
        assert_eq!(vt_ns(3, 2.5), 1_200_000_000);
    }

    #[test]
    fn set_gains_applies_and_reports_floats() {
        let mut c = ch(false);
        let r = c.handle(br#"{"cmd": "set_gains", "dl": [0, 1], "ul": [true, 0.125]}"#);
        assert!(r.contains("\"gains_dl\": [0.0, 1.0], \"gains_ul\": [1.0, 0.125]"), "{r}");
        assert_eq!(c.gains.claim_dl(0, 0, 1), vec![(1, 0.0)]);
        assert_eq!(c.gains.claim_ul(0, 1), vec![(1, vec![1.0, 0.125])]);
    }

    #[test]
    fn set_gains_at_waits_for_its_sample() {
        let mut c = ch(false);
        let r = c.handle(br#"{"cmd": "set_gains", "at": 5, "dl": [0.5, 0.5], "ul": [1, 1]}"#);
        assert!(r.contains("\"gains_dl\": [1.0, 1.0], \"gains_ul\": [0.5, 0.25]"), "not yet: {r}");
        assert_eq!(c.gains.claim_dl(0, 0, 8), vec![(5, 1.0), (3, 0.5)]);
        let r = c.handle(br#"{"cmd": "get_state"}"#);
        assert!(r.contains("\"gains_dl\": [0.5, 1.0]"), "leg 1 is not there yet: {r}");
    }

    #[test]
    fn set_gains_at_errors_change_nothing() {
        let mut c = ch(false);
        c.gains.claim_dl(0, 0, 8);
        for (req, want) in [
            (r#"{"cmd": "set_gains", "at": 7, "dl": [0, 0]}"#, "at 7 is too late: samples before 8 are already handed out"),
            (r#"{"cmd": "set_gains", "at": -1, "dl": [0, 0]}"#, "at must be a sample position, an integer >= 0: -1"),
            (r#"{"cmd": "set_gains", "at": 9.5, "dl": [0, 0]}"#, "at must be a sample position, an integer >= 0: 9.5"),
            (r#"{"cmd": "set_gains", "at": null, "dl": [0, 0]}"#, "at must be a sample position, an integer >= 0: None"),
            // with "at", a good dl is not applied either
            (r#"{"cmd": "set_gains", "at": 9, "dl": [0, 0], "ul": [1]}"#, "ul expects 2 gains, got 1"),
        ] {
            assert_eq!(c.handle(req.as_bytes()), format!("{{\"ok\": false, \"error\": \"{want}\"}}"));
        }
        assert_eq!(c.gains.claim_dl(0, 8, 8), vec![(8, 1.0)]);
    }

    #[test]
    fn set_gains_errors() {
        let mut c = ch(false);
        let e = |c: &mut Channel, s: &str| c.handle(s.as_bytes());
        assert_eq!(
            e(&mut c, r#"{"cmd": "set_gains", "dl": [2.0, 1]}"#),
            r#"{"ok": false, "error": "dl gains must be finite and within [0, 1]: [2.0, 1]"}"#
        );
        assert_eq!(
            e(&mut c, r#"{"cmd": "set_gains", "ul": [1.0]}"#),
            r#"{"ok": false, "error": "ul expects 2 gains, got 1"}"#
        );
        assert_eq!(
            e(&mut c, r#"{"cmd": "set_gains", "dl": "ab"}"#),
            r#"{"ok": false, "error": "dl gains must be finite and within [0, 1]: ab"}"#
        );
        assert_eq!(
            e(&mut c, r#"{"cmd": "set_gains", "dl": 1}"#),
            r#"{"ok": false, "error": "TypeError(\"object of type 'int' has no len()\")"}"#
        );
        // dl is applied before ul fails
        e(&mut c, r#"{"cmd": "set_gains", "dl": [0.5, 0.5], "ul": [3, 3]}"#);
        assert_eq!(c.gains.in_force().0, vec![0.5, 0.5]);
    }

    #[test]
    fn set_fading_replies_with_the_sample_it_starts_at() {
        let mut c = ch(false);
        let r = c.handle(br#"{"cmd": "set_fading", "at": 257, "dl": [12.5, null], "k_db": [null, 3]}"#);
        assert_eq!(r, r#"{"ok": true, "at": 512}"#);
        let f = c.fading.clone();
        assert!(f.claim_dl(0, 0, 512, &mut f.dl_pattern(0)).is_none());
        assert!(f.claim_dl(0, 512, 1, &mut f.dl_pattern(0)).is_some());
        assert!(f.claim_dl(1, 512, 1, &mut f.dl_pattern(1)).is_none(), "null is off");
    }

    #[test]
    fn set_fading_errors_change_nothing() {
        let mut c = ch(false);
        for (req, want) in [
            (r#""dl": [1, 1]"#, "at must be a sample position, an integer >= 0: None"),
            (r#""at": 0"#, "set_fading needs dl or ul"),
            (r#""at": 0, "dl": [1, 1], "ul": [1]"#,
             "ul must be a list of 2 entries, each null or a Doppler from 0 to 500 Hz: [1]"),
            (r#""at": 0, "dl": [1, 500.5]"#,
             "dl must be a list of 2 entries, each null or a Doppler from 0 to 500 Hz: [1, 500.5]"),
            (r#""at": 0, "dl": [1, -1]"#,
             "dl must be a list of 2 entries, each null or a Doppler from 0 to 500 Hz: [1, -1]"),
            (r#""at": 0, "dl": [1, 1], "k_db": 3"#,
             "k_db must be a list of 2 entries, each null or a number from -100 to 100: 3"),
        ] {
            let r = c.handle(format!("{{\"cmd\": \"set_fading\", {req}}}").as_bytes());
            assert_eq!(r, format!("{{\"ok\": false, \"error\": \"{want}\"}}"));
        }
        let f = c.fading.clone();
        assert!(f.claim_dl(0, 0, 4096, &mut f.dl_pattern(0)).is_none());
    }

    #[test]
    fn set_noise_replies() {
        let mut off = ch(false);
        assert_eq!(
            off.handle(br#"{"cmd": "set_noise", "dl": 0.1}"#),
            r#"{"ok": false, "error": "dl noise blocks not instantiated (NOISE_AMPLITUDE_DL was 0 at start)"}"#
        );
        assert_eq!(
            off.handle(br#"{"cmd": "set_noise", "ul": -1}"#),
            r#"{"ok": false, "error": "ul noise amplitude must be finite and >= 0"}"#
        );
        let mut on = ch(true);
        let r = on.handle(br#"{"cmd": "set_noise", "dl": 0.05}"#);
        assert!(r.contains("\"noise_dl\": 0.05,") && r.contains("\"noise_blocks_dl\": true"), "{r}");
        assert_eq!(on.amp_dl.as_ref().unwrap().get(), 0.05);
    }

    #[test]
    fn unknown_and_bad_requests() {
        let mut c = ch(false);
        assert_eq!(c.handle(b"{"), r#"{"ok": false, "error": "bad json"}"#);
        assert_eq!(c.handle(b"[1]"), r#"{"ok": false, "error": "unknown cmd None"}"#);
        assert_eq!(
            c.handle("{\"cmd\": \"x\u{e9}\"}".as_bytes()),
            r#"{"ok": false, "error": "unknown cmd 'x\u00e9'"}"#
        );
    }
}
