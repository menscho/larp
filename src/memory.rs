//! Memory and tables for one short job or one server at a time. The system
//! heap and the keyed standard hash cost more than the checks they served.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::UnsafeCell,
    hash::{BuildHasherDefault, Hasher},
    ptr::{copy_nonoverlapping, null_mut, write_bytes},
};

/// Small blocks are cut from chunks and reused by size, per thread. A block
/// may be freed by another thread, which then reuses it. Chunks stay with
/// the process.
pub struct Heap;

const STEP: usize = 16;
const LIMIT: usize = 1024;
const CHUNK: usize = 256 << 10;

struct Pool {
    free: [*mut u8; LIMIT / STEP],
    at: *mut u8,
    left: usize,
}

thread_local! {
    // Constant and without a destructor, so access never allocates.
    static POOL: UnsafeCell<Pool> = const {
        UnsafeCell::new(Pool { free: [null_mut(); LIMIT / STEP], at: null_mut(), left: 0 })
    };
}

fn small(l: &Layout) -> bool {
    l.size() <= LIMIT && l.align() <= STEP
}

/// # Safety
/// `size` is between 1 and `LIMIT`.
unsafe fn take(size: usize) -> *mut u8 {
    POOL.with(|p| unsafe {
        let p = &mut *p.get();
        let class = (size - 1) / STEP;
        let head = p.free[class];
        if !head.is_null() {
            p.free[class] = *head.cast::<*mut u8>();
            return head;
        }
        let n = (class + 1) * STEP;
        if p.left < n {
            let chunk = System.alloc(Layout::from_size_align_unchecked(CHUNK, STEP));
            if chunk.is_null() {
                return chunk;
            }
            (p.at, p.left) = (chunk, CHUNK);
        }
        let out = p.at;
        p.at = out.add(n);
        p.left -= n;
        out
    })
}

unsafe impl GlobalAlloc for Heap {
    #[inline(never)]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe {
            if small(&l) {
                take(l.size().max(1))
            } else {
                System.alloc(l)
            }
        }
    }
    #[inline(never)]
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        unsafe {
            if !small(&l) {
                return System.alloc_zeroed(l);
            }
            let p = self.alloc(l);
            if !p.is_null() {
                write_bytes(p, 0, l.size());
            }
            p
        }
    }
    #[inline(never)]
    unsafe fn dealloc(&self, b: *mut u8, l: Layout) {
        unsafe {
            if !small(&l) {
                return System.dealloc(b, l);
            }
            POOL.with(|p| {
                let head = &mut (&mut *p.get()).free[(l.size().max(1) - 1) / STEP];
                *b.cast::<*mut u8>() = *head;
                *head = b;
            });
        }
    }
    #[inline(never)]
    unsafe fn realloc(&self, b: *mut u8, l: Layout, size: usize) -> *mut u8 {
        unsafe {
            let new = Layout::from_size_align_unchecked(size, l.align());
            match (small(&l), small(&new)) {
                (true, true) if l.size().div_ceil(STEP) == size.div_ceil(STEP) => b,
                (false, false) => System.realloc(b, l, size),
                _ => {
                    let p = self.alloc(new);
                    if !p.is_null() {
                        copy_nonoverlapping(b, p, l.size().min(size));
                        self.dealloc(b, l);
                    }
                    p
                }
            }
        }
    }
}

/// Names come from the program being compiled, so an author who forces
/// collisions only slows down their own build.
#[derive(Default)]
pub struct Quick(u64);

impl Quick {
    fn mix(&mut self, word: u64) {
        let p = u128::from(self.0 ^ word ^ 0x9e37_79b9_7f4a_7c15) * 0xa076_1d64_78bd_642f;
        self.0 = p as u64 ^ (p >> 64) as u64;
    }
}

impl Hasher for Quick {
    fn write(&mut self, b: &[u8]) {
        let (words, rest) = b.as_chunks::<8>();
        for w in words {
            self.mix(u64::from_le_bytes(*w));
        }
        // The length keeps a trailing zero byte distinct from a short key.
        let tail = rest.iter().fold(0, |w, b| w << 8 | u64::from(*b));
        self.mix(tail << 8 | rest.len() as u64);
    }
    fn write_u8(&mut self, v: u8) {
        self.mix(v.into());
    }
    fn write_u32(&mut self, v: u32) {
        self.mix(v.into());
    }
    fn write_u64(&mut self, v: u64) {
        self.mix(v);
    }
    fn write_usize(&mut self, v: usize) {
        self.mix(v as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

pub type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Quick>>;
pub type HashSet<K> = std::collections::HashSet<K, BuildHasherDefault<Quick>>;
