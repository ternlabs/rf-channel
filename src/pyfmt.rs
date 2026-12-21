// SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
// SPDX-License-Identifier: Apache-2.0
//
// Python's number and list formatting, so log lines read exactly as the
// contract says (docs/CONTRACT.md): scripts parse the banner
// (`substitution pace 5.76e+06 S/s`, `ue leg fail/retry`).

/// Python `repr(float)`: shortest round-trip digits; fixed notation for
/// decimal exponents in [-4, 16), scientific (`1e-05`, `1e+16`) outside.
pub fn repr_f64(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // Rust's `{:e}` gives the shortest round-trip mantissa, e.g. "1.152e7".
    let s = format!("{:e}", x);
    let (mant, exp) = s.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if neg { "-" } else { "" };
    if (-4..16).contains(&exp) {
        let point = exp + 1; // digits before the decimal point
        let body = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            let (a, b) = digits.split_at(point as usize);
            format!("{}.{}", a, b)
        };
        format!("{}{}", sign, body)
    } else {
        let m = if digits.len() > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits.clone()
        };
        format!("{}{}e{}{:02}", sign, m, if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

/// Python `format(x, "g")`: 6 significant digits, trailing zeros dropped,
/// scientific when the exponent is < -4 or >= 6.
pub fn g(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let s = format!("{:.5e}", x); // rounds to 6 significant digits
    let (mant, exp) = s.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if (-4..6).contains(&exp) {
        let prec = (5 - exp).max(0) as usize;
        strip_zeros(&format!("{:.*}", prec, x))
    } else {
        format!("{}e{}{:02}", strip_zeros(mant), if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// Python `repr(str)` for the plain strings in our env (no escapes needed
/// beyond quotes and backslashes).
pub fn repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        if c == '\\' || c == q {
            out.push('\\');
        }
        out.push(c);
    }
    out.push(q);
    out
}

pub fn list_f64(v: &[f64]) -> String {
    format!("[{}]", v.iter().map(|x| repr_f64(*x)).collect::<Vec<_>>().join(", "))
}

pub fn list_i64(v: &[i64]) -> String {
    format!("[{}]", v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))
}

pub fn list_str(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|x| repr_str(x)).collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_matches_python() {
        // values checked against CPython 3 repr()
        for (x, want) in [
            (1.0, "1.0"), (0.5, "0.5"), (0.1, "0.1"), (0.178, "0.178"),
            (0.0, "0.0"), (1e-05, "1e-05"), (0.0001, "0.0001"), (123.0, "123.0"),
            (1e16, "1e+16"), (1234567890123456.0, "1234567890123456.0"),
            (-0.25, "-0.25"), (0.30000000000000004, "0.30000000000000004"),
            (2.5e-07, "2.5e-07"),
        ] {
            assert_eq!(repr_f64(x), want, "repr({x})");
        }
    }

    #[test]
    fn g_matches_python() {
        for (x, want) in [
            (11.52e6, "1.152e+07"), (5.76e6, "5.76e+06"), (1.0, "1"), (30.0, "30"),
            (0.0, "0"), (0.5, "0.5"), (100000.0, "100000"), (1000000.0, "1e+06"),
            (0.0001, "0.0001"), (0.00001, "1e-05"), (2.5, "2.5"), (123456.7, "123457"),
            (0.12, "0.12"), (1234567.0, "1.23457e+06"),
        ] {
            assert_eq!(g(x), want, "g({x})");
        }
    }

    #[test]
    fn lists() {
        assert_eq!(list_f64(&[1.0, 0.5]), "[1.0, 0.5]");
        assert_eq!(list_i64(&[0, 1000]), "[0, 1000]");
        assert_eq!(list_str(&["tcp://a:1".into()]), "['tcp://a:1']");
        assert_eq!(repr_str("it's"), "\"it's\"");
    }
}
