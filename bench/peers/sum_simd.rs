// The algorithm of Larp's decimal reader: find all separators of a block
// at once, then convert up to 16 digits with multiply-add instructions.
use std::arch::x86_64::*;
use std::io::{self, Read};

const SIZE: usize = 65536;

#[target_feature(enable = "avx2,ssse3")]
fn separators(p: &[u8; 64]) -> u64 {
    let nine = _mm256_set1_epi8(9);
    let zero = _mm256_set1_epi8(b'0' as i8);
    let half = |at: usize| unsafe {
        let v = _mm256_sub_epi8(_mm256_loadu_si256(p.as_ptr().add(at).cast()), zero);
        !_mm256_movemask_epi8(_mm256_cmpeq_epi8(_mm256_min_epu8(v, nine), v)) as u32
    };
    u64::from(half(0)) | u64::from(half(32)) << 32
}

#[target_feature(enable = "avx2,ssse3")]
fn digits16(p: &[u8; 16], n: usize) -> u64 {
    let rev = _mm_setr_epi8(15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0);
    let v = unsafe { _mm_loadu_si128(p.as_ptr().cast()) };
    let keep = _mm_cmplt_epi8(rev, _mm_set1_epi8(n as i8));
    let v = _mm_and_si128(_mm_and_si128(v, keep), _mm_set1_epi8(15));
    let pairs = _mm_maddubs_epi16(v, _mm_set1_epi16(0x010a));
    let groups = _mm_madd_epi16(pairs, _mm_set1_epi32(0x0001_0064));
    let words = _mm_packs_epi32(groups, groups);
    let big = _mm_cvtsi128_si64(_mm_madd_epi16(words, _mm_set1_epi32(0x0001_2710))) as u64;
    (big & 0xffff_ffff) * 100_000_000 + (big >> 32)
}

fn slow(bytes: &[u8], mut value: u64) -> u64 {
    for c in bytes {
        value = value.wrapping_mul(10).wrapping_add(u64::from(c - b'0'));
    }
    value
}

#[target_feature(enable = "avx2,ssse3,bmi1,popcnt")]
fn run() -> u64 {
    let mut data = [0u8; SIZE];
    let mut stdin = io::stdin().lock();
    let (mut value, mut total) = (0u64, 0u64);
    loop {
        let n = stdin.read(&mut data).unwrap();
        if n == 0 {
            return total.wrapping_add(value);
        }
        let mut start = 0;
        let mut base = 0;
        let mut finish = |start: &mut usize, end: usize| {
            assert!(matches!(data[end], b' ' | b'\t' | b'\r' | b'\n'));
            let digits = end - *start;
            total = total.wrapping_add(if value == 0 && digits <= 16 && end >= 16 {
                digits16(data[end - 16..end].try_into().unwrap(), digits)
            } else {
                slow(&data[*start..end], value)
            });
            value = 0;
            *start = end + 1;
        };
        while base + 64 <= n {
            let mut ends = separators(data[base..base + 64].try_into().unwrap());
            while ends != 0 {
                finish(&mut start, base + ends.trailing_zeros() as usize);
                ends &= ends - 1;
            }
            base += 64;
        }
        for end in base..n {
            if !data[end].is_ascii_digit() {
                finish(&mut start, end);
            }
        }
        value = slow(&data[start..n], value);
    }
}

fn main() {
    assert!(is_x86_feature_detected!("avx2"));
    println!("{}", unsafe { run() });
}
