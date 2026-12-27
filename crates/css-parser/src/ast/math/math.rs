//! Port of `src/ast/math/math.ts`.

use crate::ast::types::EnumToken;
use crate::syntax::syntax::minify_number;
use crate::utils::number::{js_number_to_string, js_round};

/// a number or a fraction `[numerator, denominator]`
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumOrFraction {
    /// a number
    Num(f64),
    /// a fraction: numerator and denominator
    Fraction(f64, f64),
}

/// greatest common divisor
pub fn gcd(x: f64, y: f64) -> f64 {
    let mut x = x.abs();
    let mut y = y.abs();
    if x == y {
        return x;
    }
    if y > x {
        std::mem::swap(&mut x, &mut y);
    }
    // `while (y)`: 0 and NaN are falsy
    while y != 0.0 && !y.is_nan() {
        let t = y;
        y = x % y;
        x = t;
    }
    x
}

/// the fraction with the shortest rendered value, the reduced one when the lengths are equal
fn shortest_fraction(original: (f64, f64), reduced: (f64, f64)) -> (f64, f64) {
    let original_length = minify_number(original.0).len() + minify_number(original.1).len();
    let reduced_length = minify_number(reduced.0).len() + minify_number(reduced.1).len();
    if original_length < reduced_length { original } else { reduced }
}

/// compute an arithmetic operation. non-integer quotients are kept as fractions
pub fn compute(a: NumOrFraction, b: NumOrFraction, op: u8) -> NumOrFraction {
    // NaN and the infinities are not fractions
    if matches!(a, NumOrFraction::Num(n) if !n.is_finite()) || matches!(b, NumOrFraction::Num(n) if !n.is_finite()) {
        let value = |v: NumOrFraction| match v {
            NumOrFraction::Num(n) => n,
            NumOrFraction::Fraction(n, d) => n / d,
        };
        let (x, y) = (value(a), value(b));
        return NumOrFraction::Num(match op {
            EnumToken::Add => x + y,
            EnumToken::Sub => x - y,
            EnumToken::Mul => x * y,
            _ => x / y,
        });
    }
    if let (NumOrFraction::Num(a), NumOrFraction::Num(b)) = (a, b) {
        match op {
            EnumToken::Add => return NumOrFraction::Num(a + b),
            EnumToken::Sub => return NumOrFraction::Num(a - b),
            EnumToken::Mul => return NumOrFraction::Num(a * b),
            _ => {
                let r = simplify(a, b);
                if r.1 == 1.0 {
                    return NumOrFraction::Num(r.0);
                }
                let k = r.0 / r.1;
                let val = shortest_fraction((a, b), r);
                let quotient = minify_number(k);
                // the shortest value: the number is used when it is rendered without rounding (see minify_number()),
                // `1/8` is `.125`, `1/3` is kept
                return if quotient.parse::<f64>().ok() == Some(k)
                    && quotient.len() <= minify_number(val.0).len() + 1 + minify_number(val.1).len()
                {
                    NumOrFraction::Num(k)
                } else {
                    NumOrFraction::Fraction(val.0, val.1)
                };
            }
        }
    }
    let l1 = match a {
        NumOrFraction::Num(n) => (n, 1.0),
        NumOrFraction::Fraction(n, d) => (n, d),
    };
    let r1 = match b {
        NumOrFraction::Num(n) => (n, 1.0),
        NumOrFraction::Fraction(n, d) => (n, d),
    };
    let (l2, r2) = match op {
        EnumToken::Add => (l1.0 * r1.1 + l1.1 * r1.0, l1.1 * r1.1),
        EnumToken::Sub => (l1.0 * r1.1 - l1.1 * r1.0, l1.1 * r1.1),
        EnumToken::Mul => (l1.0 * r1.0, l1.1 * r1.1),
        _ => (l1.0 * r1.1, l1.1 * r1.0),
    };
    let a2 = simplify(l2, r2);
    if a2.1 == 1.0 {
        return NumOrFraction::Num(a2.0);
    }
    let val = shortest_fraction((l2, r2), a2);
    NumOrFraction::Fraction(val.0, val.1)
}

/// the number of decimals of the non integer values, 0 when they are all integers
pub fn rem(a: &[f64]) -> usize {
    if a.iter().any(|i| !(i.is_finite() && i.fract() == 0.0)) {
        return a
            .iter()
            .map(|&b| {
                let value = js_number_to_string(b).to_lowercase();
                let mut parts = value.split('e');
                let decimals = parts.next().and_then(|mantissa| mantissa.split('.').nth(1)).map_or(0, |d| d.len() as i64);
                let exponent = parts.next().and_then(|e| e.parse::<i64>().ok()).unwrap_or(0);
                (decimals - exponent).max(0) as usize
            })
            .fold(0, usize::max);
    }
    0
}

/// simplify a fraction
pub fn simplify(a: f64, b: f64) -> (f64, f64) {
    if !a.is_finite() || !b.is_finite() || b == 0.0 {
        return (a, b);
    }
    let (a, b) = if b < 0.0 { (-a, -b) } else { (a, b) };
    let scale = 10f64.powi(rem(&[a, b]) as i32);
    let numerator = js_round(a * scale);
    let denominator = js_round(b * scale);
    if !is_safe_integer(numerator) || !is_safe_integer(denominator) || denominator == 0.0 {
        let g = gcd(a, b);
        return if g > 1.0 { (a / g, b / g) } else { (a, b) };
    }
    let g = gcd(numerator, denominator);
    let fraction = if g > 1.0 { (numerator / g, denominator / g) } else { (numerator, denominator) };
    if fraction.1 == 1.0 { fraction } else { shortest_fraction((a, b), fraction) }
}

/// `Number.isSafeInteger()` of a rounded number
fn is_safe_integer(v: f64) -> bool {
    v.abs() <= 9007199254740991.0
}
