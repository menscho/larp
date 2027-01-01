use std::io::{self, Read};

#[inline]
fn decimal8(x: u64) -> u64 {
    let v = x & 0x0f0f0f0f0f0f0f0f;
    let v = (v * 10 + (v >> 8)) & 0x00ff00ff00ff00ff;
    let v = (v * 100 + (v >> 16)) & 0x0000ffff0000ffff;
    u64::from(v as u32) * 10000 + (v >> 32)
}

fn main() {
    const POW10: [u64; 8] = [1, 10, 100, 1000, 10000, 100000, 1000000, 10000000];
    let mut stdin = io::stdin().lock();
    let mut data = [0; 65536];
    let (mut value, mut total) = (0u64, 0u64);
    loop {
        let n = stdin.read(&mut data).unwrap();
        if n == 0 {
            break;
        }
        let mut bytes = &data[..n];
        while bytes.len() >= 8 {
            let word = u64::from_le_bytes(bytes[..8].try_into().unwrap());
            let stop =
                ((word - 0x3030303030303030) | (word + 0x4646464646464646)) & 0x8080808080808080;
            if stop == 0 {
                value = value * 100000000 + decimal8(word);
                bytes = &bytes[8..];
                continue;
            }
            let k = (stop.trailing_zeros() >> 3) as usize;
            if k != 0 {
                value = value * POW10[k] + decimal8(word << ((8 - k) * 8));
            }
            assert!(matches!(bytes[k], b' ' | b'\t' | b'\r' | b'\n'));
            total += value;
            value = 0;
            bytes = &bytes[k + 1..];
        }
        for &c in bytes {
            if c.is_ascii_digit() {
                value = value * 10 + u64::from(c - b'0');
            } else {
                assert!(matches!(c, b' ' | b'\t' | b'\r' | b'\n'));
                total += value;
                value = 0;
            }
        }
    }
    println!("{}", total + value);
}
