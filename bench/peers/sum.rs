use std::io::{self, Read};

fn main() {
    let mut data = [0u8; 8192];
    let mut stdin = io::stdin().lock();
    let (mut value, mut total) = (0u64, 0u64);
    loop {
        let n = stdin.read(&mut data).unwrap();
        if n == 0 {
            break;
        }
        for &c in &data[..n] {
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
