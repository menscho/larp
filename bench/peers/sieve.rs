fn count_primes(limit: usize) -> u64 {
    let mut composite = vec![false; limit];
    let mut n = 0;
    for p in 2..limit {
        if composite[p] {
            continue;
        }
        n += 1;
        let mut j = p * p;
        while j < limit {
            composite[j] = true;
            j += p;
        }
    }
    n
}

fn main() {
    println!("{}", count_primes(16777216));
}
