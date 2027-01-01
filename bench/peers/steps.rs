fn steps(mut x: u64) -> u64 {
    let mut n = 0;
    while x > 1 {
        x = if x & 1 == 0 { x >> 1 } else { x * 3 + 1 };
        n += 1;
    }
    n
}

fn main() {
    println!("{}", (1..=1_000_000).map(steps).sum::<u64>());
}
