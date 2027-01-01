//! PIE with eager libSystem bindings and an ad-hoc CodeDirectory.
use crate::link::{Image, MAC_PAGE as PAGE, RDATA, TEXT};

fn words(b: &mut Vec<u8>, ns: &[u32]) {
    for n in ns {
        b.extend(n.to_le_bytes());
    }
}
fn name(b: &mut Vec<u8>, s: &str) {
    b.extend(s.as_bytes());
    b.resize(b.len() + 16 - s.len(), 0);
}
struct Segment {
    name: &'static str,
    address: u64,
    size: u32,
    offset: u32,
    bytes: u32,
    mode: u32,
}
impl Segment {
    fn write(self, b: &mut Vec<u8>, sections: &[(&str, u32, u32, u32)]) {
        let n = sections.len() as u32;
        words(b, &[0x19, 72 + 80 * n]);
        name(b, self.name);
        for x in [
            self.address,
            if self.name == "__PAGEZERO" {
                1 << 32
            } else {
                self.size.into()
            },
            self.offset.into(),
            self.bytes.into(),
        ] {
            b.extend(x.to_le_bytes());
        }
        words(b, &[self.mode, self.mode, n, 0]);
        for &(s, at, len, flags) in sections {
            name(b, s);
            name(b, self.name);
            let offset = if flags == 1 { 0 } else { at };
            words(b, &[at, 1, len, 0, offset, 0, 0, 0, flags, 0, 0, 0]);
        }
    }
}

pub fn file(image: &Image, arm: bool) -> Vec<u8> {
    let base = 1u64 << 32;
    let parts = image.parts();
    let (data, init, size, _) = parts.last().unwrap();
    let data = *data;
    let raw = (init.len() as u32).next_multiple_of(PAGE);
    let link = data + raw;
    let vm = size.next_multiple_of(PAGE);
    let mut out = vec![0; link as usize];
    let mut sections = Vec::new();
    for (at, b, n, flags) in parts {
        out[*at as usize..][..b.len()].copy_from_slice(b);
        match *flags {
            TEXT => sections.push(("__text", *at, *n, 0x80000400)),
            RDATA => sections.push(("__const", *at, *n, 0)),
            _ => {}
        }
    }
    // DYLD_INFO_ONLY. Segment 2 is writable and begins with the import slots.
    let mut names = vec![0];
    let mut symbols = Vec::new();
    for (_, symbol, at) in &image.imports {
        words(&mut symbols, &[names.len() as u32, 0x01000001, 0, 0]);
        out.extend([0x11, 0x40, b'_']);
        out.extend(symbol.as_bytes());
        out.extend([0, 0x51, 0x72, (*at - data) as u8, 0x90]);
        names.push(b'_');
        names.extend(symbol.as_bytes());
        names.push(0);
    }
    out.push(0);
    out.resize(out.len().next_multiple_of(8), 0);
    let sym = out.len() as u32;
    out.extend(symbols);
    let strings = out.len() as u32;
    out.extend(names);
    out.resize(out.len().next_multiple_of(16), 0);
    let sig = out.len() as u32;
    let pages = sig.div_ceil(4096);
    let len = 20 + 96 + 32 * pages;
    let end = sig + len;
    let mut cmds = Vec::new();
    Segment {
        name: "__PAGEZERO",
        address: 0,
        size: 0,
        offset: 0,
        bytes: 0,
        mode: 0,
    }
    .write(&mut cmds, &[]);
    Segment {
        name: "__TEXT",
        address: base,
        size: data,
        offset: 0,
        bytes: data,
        mode: 5,
    }
    .write(&mut cmds, &sections);
    let bytes = init.len() as u32;
    let mut writable = vec![("__data", data, bytes, 0)];
    if *size > bytes {
        writable.push(("__bss", data + bytes, *size - bytes, 1));
    }
    Segment {
        name: "__DATA",
        address: base + u64::from(data),
        size: vm,
        offset: data,
        bytes: raw,
        mode: 3,
    }
    .write(&mut cmds, &writable);
    Segment {
        name: "__LINKEDIT",
        address: base + u64::from(data + vm),
        size: (end - link).next_multiple_of(PAGE),
        offset: link,
        bytes: end - link,
        mode: 1,
    }
    .write(&mut cmds, &[]);
    words(
        &mut cmds,
        &[0x80000022, 48, 0, 0, link, sym - link, 0, 0, 0, 0, 0, 0],
    );
    let n = image.imports.len() as u32;
    words(&mut cmds, &[2, 24, sym, n, strings, sig - strings]);
    words(
        &mut cmds,
        &[11, 80, 0, 0, 0, 0, 0, n, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    words(&mut cmds, &[14, 32, 12]);
    cmds.extend(b"/usr/lib/dyld\0");
    cmds.extend([0; 6]);
    words(&mut cmds, &[0x1b, 24]);
    let mut uuid = sha256(&out);
    uuid[6] = uuid[6] & 15 | 0x50;
    uuid[8] = uuid[8] & 63 | 0x80;
    cmds.extend(&uuid[..16]);
    words(&mut cmds, &[0x32, 24, 1, 0xb0000, 0xb0000, 0]);
    words(&mut cmds, &[0x80000028, 24, image.entry(), 0, 0, 0]);
    let lib = &image.imports[0].0;
    let cmdsize = (25 + lib.len()).next_multiple_of(8);
    words(&mut cmds, &[12, cmdsize as u32, 24, 2, 0x10000, 0x10000]);
    cmds.extend(lib.as_bytes());
    cmds.resize(cmds.len() + cmdsize - 24 - lib.len(), 0);
    words(&mut cmds, &[0x1d, 16, sig, len]);
    let mut header = Vec::new();
    words(
        &mut header,
        &[
            0xfeedfacf,
            if arm { 0x100000c } else { 0x1000007 },
            if arm { 0 } else { 3 },
            2,
            13,
            cmds.len() as u32,
            0x200085,
            0,
        ],
    );
    header.extend(cmds);
    assert!(header.len() <= parts[0].0 as usize);
    out[..header.len()].copy_from_slice(&header);

    // Embedded signature, one SHA-256 hash per 4 KiB of the signed prefix.
    let mut signature = Vec::new();
    for x in [
        0xfade0cc0,
        len,
        1,
        0,
        20,
        0xfade0c02,
        len - 20,
        0x20400,
        0x20002,
        96,
        88,
        0,
        pages,
        sig,
        0x2002000c,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        data,
        0,
        1,
    ] {
        signature.extend(x.to_be_bytes());
    }
    signature.extend(b"larp\0\0\0\0");
    for page in out.chunks(4096) {
        signature.extend(sha256(page));
    }
    assert_eq!(signature.len(), len as usize);
    out.extend(signature);
    out
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut tail = [0u8; 128];
    let (blocks, rest) = bytes.as_chunks::<64>();
    let n = if rest.len() < 56 { 64 } else { 128 };
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 128;
    tail[n - 8..n].copy_from_slice(&(bytes.len() as u64 * 8).to_be_bytes());
    for block in blocks.iter().chain(tail[..n].as_chunks::<64>().0) {
        let mut w = [0u32; 64];
        for (x, b) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *x = u32::from_be_bytes(*b);
        }
        for i in 16..64 {
            let x = w[i - 15];
            let y = w[i - 2];
            let s = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let t = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s)
                .wrapping_add(w[i - 7])
                .wrapping_add(t);
        }
        let mut v = state;
        for i in 0..64 {
            let [a, b, c, d, e, f, g, h] = v;
            let s = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let u = h
                .wrapping_add(s)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let z = t.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v = [u.wrapping_add(z), a, b, c, d.wrapping_add(u), e, f, g];
        }
        for (x, y) in state.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0; 32];
    for (x, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *x = v.to_be_bytes();
    }
    out
}

#[test]
fn digest() {
    assert_eq!(
        sha256(b"abc"),
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad
        ]
    );
}
