//! Constants for `maths.larp`, worked out on pairs of floats.

type Pair = (f64, f64);
const LN2: Pair = (std::f64::consts::LN_2, 2.319046813846299e-17);
const PI: Pair = (std::f64::consts::PI, 1.2246467991473532e-16);

fn add(a: Pair, b: Pair) -> Pair {
    let p = a.0 + b.0;
    let t = p - a.0;
    let e = ((a.0 - (p - t)) + (b.0 - t)) + (a.1 + b.1);
    let r = p + e;
    (r, e - (r - p))
}
fn mul(a: Pair, b: Pair) -> Pair {
    let p = a.0 * b.0;
    let e = a.0.mul_add(b.0, -p) + (a.0 * b.1 + a.1 * b.0);
    let r = p + e;
    (r, e - (r - p))
}
/// A fraction of whole numbers.
fn part(a: f64, b: f64) -> Pair {
    let q = a / b;
    (q, -q.mul_add(b, -a) / b)
}
/// The sum of x ** k / k over the odd k, with changing signs for an arctangent.
fn odd(x: Pair, sign: f64) -> Pair {
    let (z, mut power, mut sum) = (mul(x, (x.0 * sign, x.1 * sign)), x, x);
    for k in (3..90).step_by(2) {
        power = mul(power, z);
        sum = add(sum, mul(power, part(1.0, f64::from(k))));
    }
    sum
}

/// 0 has factors near 64 / (64 + i) and their negative logarithms, whose first
/// parts are short enough to add a multiple of the logarithm of 2, 1 the powers
/// 2 ** (i / 256), 2 the arctangents of i / 8,
/// 3 the sines and cosines of i * pi / 64, where the first part of a cosine is
/// short.
pub fn table(kind: u64) -> Vec<u8> {
    let mut out = Vec::new();
    match kind {
        0 => {
            for i in 64..=128 {
                let n = f64::from((32768 + i / 2) / i);
                let l = odd(part(512.0 - n, 512.0 + n), 1.0);
                let l = add(l, l);
                let short = (l.0 * 8589934592.0).floor() / 8589934592.0;
                out.extend([n / 512.0, short, (l.0 - short) + l.1]);
            }
        }
        1 => {
            for i in 0..256 {
                let x = mul(LN2, (f64::from(i) / 256.0, 0.0));
                let (mut term, mut sum) = ((1.0, 0.0), (1.0, 0.0));
                for k in 1..30 {
                    term = mul(mul(term, x), part(1.0, f64::from(k)));
                    sum = add(sum, term);
                }
                out.extend([sum.0, sum.1]);
            }
        }
        2 => {
            let mut sum = (0.0, 0.0);
            for i in 0..9 {
                if i > 0 {
                    sum = add(sum, odd(part(8.0, f64::from(64 + i * (i - 1))), -1.0));
                }
                out.extend([sum.0, sum.1]);
            }
        }
        _ => {
            let sine = |i: u32| {
                let k = if i % 64 > 32 { 64 - i % 64 } else { i % 64 };
                let sign = if i % 128 < 64 { 1.0 } else { -1.0 };
                let x = mul(PI, (f64::from(k) / 64.0 * sign, 0.0));
                let (z, mut term, mut sum) = (mul(x, x), x, x);
                for k in (3..36).step_by(2) {
                    term = mul(mul(term, z), part(-1.0, f64::from(k * (k - 1))));
                    sum = add(sum, term);
                }
                sum
            };
            for i in 0..128 {
                let (s, c) = (sine(i), sine(i + 32));
                let short = f64::from_bits(c.0.to_bits() & !0x7ff_ffff);
                out.extend([s.0, s.1, short, (c.0 - short) + c.1]);
            }
        }
    }
    out.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows<const N: usize>(kind: u64) -> Vec<[f64; N]> {
        let all = table(kind);
        let all: Vec<f64> = all
            .chunks(8)
            .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
            .collect();
        all.chunks(N).map(|r| r.try_into().unwrap()).collect()
    }

    /// Identities between the entries hold to far more digits than a float has.
    #[test]
    fn entries_are_exact() {
        let near = |a: Pair, b: Pair, what: &str, i: usize| {
            let d = add(a, (-b.0, -b.1));
            assert!(d.0.abs() < 4e-31, "{what} {i}: {a:?} {b:?}");
        };
        let exp = rows::<2>(1);
        for i in 0..128 {
            let x = (exp[i][0], exp[i][1]);
            near(mul(x, x), (exp[2 * i][0], exp[2 * i][1]), "power", i);
        }
        let half = (exp[128][0], exp[128][1]);
        near(mul(half, half), (2.0, 0.0), "root of 2", 0);
        for (i, [s, t, c, d]) in rows::<4>(3).into_iter().enumerate() {
            let (s, c) = ((s, t), add((c, 0.0), (d, 0.0)));
            let one = add(mul(s, s), mul(c, c));
            // The rest of a short cosine is one float.
            assert!((one.0 - 1.0 + one.1).abs() < 1e-23, "circle {i}: {one:?}");
        }
        let arc = rows::<2>(2);
        near(
            (arc[8][0], arc[8][1]),
            (PI.0 / 4.0, PI.1 / 4.0),
            "quarter",
            8,
        );
        let log = rows::<3>(0);
        assert_eq!((log[0][1], log[0][2], log[64][0]), (0.0, 0.0, 0.5));
        near((log[64][1], log[64][2]), LN2, "log", 64);
    }
}
