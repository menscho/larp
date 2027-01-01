//! LLD reserves section headers before merging sections. Our final two or
//! three headers often fit in one file-aligned block. Only repack the known
//! unsigned, stripped PE32+ layout emitted by this build, never input files.
pub fn compact(image: &mut Vec<u8>) -> bool {
    if image.len() < 1536 || !image.starts_with(b"MZ") {
        return false;
    }
    let word = |i: usize| u16::from_le_bytes(image[i..i + 2].try_into().unwrap()) as usize;
    let dword = |i: usize| u32::from_le_bytes(image[i..i + 4].try_into().unwrap()) as usize;
    let pe = dword(60);
    if !(64..=128).contains(&pe)
        || dword(pe) != 0x4550
        || word(pe + 4) != 0x8664
        || dword(pe + 12) != 0
        || dword(pe + 16) != 0
        || word(pe + 20) != 240
    {
        return false;
    }
    let n = word(pe + 6);
    let opt = pe + 24;
    let start = opt + 240;
    let end = start + 40 * n;
    if !(2..=3).contains(&n)
        || end > 512
        || image[end..1024].iter().any(|b| *b != 0)
        || word(opt) != 0x20b
        || dword(opt + 32) != 4096
        || dword(opt + 36) != 512
        || dword(opt + 60) != 1024
        || dword(opt + 64) != 0
        || dword(opt + 108) != 16
        || dword(opt + 144) != 0
        || dword(opt + 148) != 0
    {
        return false;
    }
    let debug = dword(opt + 160);
    let debug_len = dword(opt + 164);
    if debug_len == 0 || !debug_len.is_multiple_of(28) {
        return false;
    }
    let mut pointers = Vec::new();
    let mut raw_end = 1024;
    let mut found = false;
    for s in (start..end).step_by(40) {
        let base = dword(s + 12);
        let len = dword(s + 16);
        let raw = dword(s + 20);
        if dword(s + 24) != 0 || dword(s + 28) != 0 || base < 4096 {
            return false;
        }
        if len == 0 && raw == 0 {
            continue;
        }
        if raw != raw_end || !len.is_multiple_of(512) || raw + len > image.len() {
            return false;
        }
        pointers.push((s + 20, raw));
        raw_end += len;
        if base <= debug && debug + debug_len <= base + len {
            let at = raw + (debug - base);
            for entry in (at..at + debug_len).step_by(28) {
                let size = dword(entry + 16);
                let rva = dword(entry + 20);
                let off = dword(entry + 24);
                if off == 0 && size == 0 {
                    continue;
                }
                if off < raw || off + size > raw_end || rva != base + (off - raw) {
                    return false;
                }
                pointers.push((entry + 24, off));
            }
            found = true;
        }
    }
    if !found || raw_end != image.len() {
        return false;
    }
    // Header size and file offsets change. Section RVAs, contents, page
    // protections and the exception table keep the same in-memory layout.
    pointers.push((opt + 60, 1024));
    for (field, old) in pointers {
        image[field..field + 4].copy_from_slice(&((old - 512) as u32).to_le_bytes());
    }
    image.drain(512..1024);
    true
}
