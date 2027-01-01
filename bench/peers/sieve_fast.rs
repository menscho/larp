fn main() {
    const LIMIT: usize = 16777216;
    let mut odd = vec![0u8; LIMIT / 16];
    odd[0] = 1;
    let mut p: usize = 3;
    while p * p < LIMIT {
        let i = p / 2;
        if odd[i >> 3] & (1 << (i & 7)) == 0 {
            let mut j = p * p / 2;
            while j < LIMIT / 2 {
                odd[j >> 3] |= 1 << (j & 7);
                j += p;
            }
        }
        p += 2;
    }
    let crossed = odd
        .chunks_exact(8)
        .map(|w| u64::from_le_bytes(w.try_into().unwrap()).count_ones() as usize)
        .sum::<usize>();
    println!("{}", 1 + LIMIT / 2 - crossed);
}
