fn steps(start: u64) -> u64 {
    assert!(start != 0);
    let mut n = start.trailing_zeros() as u64;
    let mut x = start >> n;
    while x > 1 {
        let y = x * 3 + 1;
        let k = y.trailing_zeros();
        x = y >> k;
        n += 1 + k as u64;
    }
    n
}

fn main() {
    println!("{}", (1..=1_000_000).map(steps).sum::<u64>());
}
