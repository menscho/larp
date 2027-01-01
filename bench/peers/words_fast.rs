// The same table, hash and streaming input as bench/words.larp.
use std::io::{self, Read};

fn main() {
    const SLOTS: usize = 262144;
    #[derive(Clone, Copy, Default)]
    struct Slot {
        hash: u64,
        count: u32,
        start: u32,
        size: u32,
    }
    let mut slots = vec![Slot::default(); SLOTS];
    let mut text = Vec::with_capacity(2097152);
    let (mut distinct, mut top) = (0u64, 0u32);
    let mut add = |w: &[u8]| {
        let mut h = w.len() as u64;
        for &c in w {
            h = (h ^ u64::from(c)).wrapping_mul(1099511628211);
        }
        let mut i = (h.wrapping_mul(11400714819323198485) >> 46) as usize;
        loop {
            let s = &mut slots[i];
            if s.count == 0 {
                *s = Slot { hash: h, count: 1, start: text.len() as u32, size: w.len() as u32 };
                text.extend_from_slice(w);
                distinct += 1;
                top = top.max(1);
                return;
            }
            if s.hash == h && &text[s.start as usize..][..s.size as usize] == w {
                s.count += 1;
                top = top.max(s.count);
                return;
            }
            i = (i + 1) % SLOTS;
        }
    };
    let mut data = vec![0u8; 65536];
    let mut stdin = io::stdin().lock();
    let mut kept = 0;
    loop {
        let n = stdin.read(&mut data[kept..]).unwrap();
        let end = kept + n;
        let mut at = 0;
        for i in kept..end {
            if data[i].is_ascii_whitespace() {
                if i > at {
                    add(&data[at..i]);
                }
                at = i + 1;
            }
        }
        if n == 0 {
            if end > at {
                add(&data[at..end]);
            }
            break;
        }
        assert!(at > 0 || end < data.len(), "word too long");
        data.copy_within(at..end, 0);
        kept = end - at;
    }
    println!("{distinct} {top}");
}
