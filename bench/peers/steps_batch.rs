fn main() {
    let mut total = 0u64;
    for first in (1u64..=1_000_000).step_by(5) {
        let mut x = [0; 5];
        let mut n = [0; 5];
        for lane in 0..5 {
            let start = first + lane as u64;
            n[lane] = start.trailing_zeros() as u64;
            x[lane] = start >> n[lane];
        }
        loop {
            let mut active = false;
            for lane in 0..5 {
                if x[lane] > 1 {
                    active = true;
                    let y = x[lane] * 3 + 1;
                    let k = y.trailing_zeros();
                    x[lane] = y >> k;
                    n[lane] += 1 + k as u64;
                }
            }
            if !active {
                break;
            }
        }
        total += n.iter().sum::<u64>();
    }
    println!("{total}");
}
