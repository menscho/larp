fn main() {
    const LIMIT: usize = 16777216;
    let mut odd = vec![0u64; LIMIT / 128];
    odd[0] = 1;
    let mut p: usize = 3;
    while p * p < LIMIT {
        let i = p / 2;
        if odd[i >> 6] & (1 << (i & 63)) == 0 {
            let mut j = p * p / 2;
            if p <= 32 {
                let base = j.next_multiple_of(64);
                while j < base {
                    odd[j >> 6] |= 1 << (j & 63);
                    j += p;
                }
                let mut mask = 0;
                while j < base + 64 {
                    mask |= 1u64 << (j - base);
                    j += p;
                }
                let phase = 64 % p;
                for word in &mut odd[base >> 6..] {
                    *word |= mask;
                    mask = (mask >> phase) | (mask << (p - phase));
                }
            } else {
                while j < LIMIT / 2 {
                    odd[j >> 6] |= 1 << (j & 63);
                    j += p;
                }
            }
        }
        p += 2;
    }
    let crossed = odd.iter().map(|w| w.count_ones() as usize).sum::<usize>();
    println!("{}", 1 + LIMIT / 2 - crossed);
}
