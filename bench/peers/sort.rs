fn main() {
    let mut v = vec![0u32; 4194304];
    let mut x = 88172645463325252u64;
    for e in &mut v {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *e = (x >> 32) as u32;
    }
    v.sort_unstable();
    let sum = (1u64..).zip(&v).fold(0u64, |s, (i, &e)| s.wrapping_add(i * u64::from(e)));
    println!("{sum}");
}
