use std::io::{self, Read};

fn main() {
    let mut data = [0u8; 524288];
    let mut stdin = io::stdin().lock();
    let mut total = 0u64;
    loop {
        let n = stdin.read(&mut data).unwrap();
        if n == 0 {
            break;
        }
        total += memchr::memchr_iter(b'\n', &data[..n]).count() as u64;
    }
    println!("{total}");
}
