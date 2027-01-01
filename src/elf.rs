//! Static ELF64. Headers share the first load segment with the code.
use crate::link::{BASE, Image, PAGE, RDATA, TEXT};

pub const HEADERS: u64 = 64 + 4 * 56;

pub fn file(image: &Image, arm: bool) -> Vec<u8> {
    let page = if arm { crate::link::ARM_PAGE } else { PAGE };
    assert!(image.imports.is_empty());
    let mut out = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    out.extend([2, 0, if arm { 183 } else { 62 }, 0, 1, 0, 0, 0]); // ET_EXEC, EM_AARCH64 or EM_X86_64
    out.extend((BASE + u64::from(image.entry())).to_le_bytes());
    out.extend(64u64.to_le_bytes());
    out.extend([0; 12]);
    out.extend([
        64,
        0,
        56,
        0,
        image.parts().len() as u8 + 1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ]);

    for (i, (at, data, size, flags)) in image.parts().iter().enumerate() {
        let mode = match *flags {
            TEXT => 5,
            RDATA => 4,
            _ => 6,
        };
        let addr = BASE + u64::from(*at);
        out.extend(1u32.to_le_bytes()); // PT_LOAD
        out.extend(u32::to_le_bytes(mode));
        for n in [
            u64::from(*at - i as u32 * page),
            addr,
            addr,
            data.len() as u64,
            u64::from(*size),
            u64::from(page),
        ] {
            out.extend(n.to_le_bytes());
        }
    }
    out.extend(0x6474_e551u32.to_le_bytes()); // PT_GNU_STACK, RW
    out.extend(6u32.to_le_bytes());
    out.extend([0; 48]);
    out.resize(HEADERS as usize, 0);
    for (_, data, _, flags) in image.parts() {
        let skip = if *flags == TEXT { HEADERS as usize } else { 0 };
        out.extend(&data[skip..]);
    }
    out
}
