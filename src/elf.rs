//! Static ELF64. Keep the linker's page layout and preferred base.
use crate::link::{BASE, Image, RDATA, TEXT};

pub fn file(image: &Image) -> Vec<u8> {
    assert!(image.imports.is_empty());
    let mut out = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    out.extend([2, 0, 62, 0, 1, 0, 0, 0]); // ET_EXEC, EM_X86_64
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

    for (at, data, size, flags) in image.parts() {
        let mode = match *flags {
            TEXT => 5,
            RDATA => 4,
            _ => 6,
        };
        let addr = BASE + u64::from(*at);
        out.extend(1u32.to_le_bytes()); // PT_LOAD
        out.extend(u32::to_le_bytes(mode));
        for n in [
            u64::from(*at),
            addr,
            addr,
            data.len() as u64,
            u64::from(*size),
            4096,
        ] {
            out.extend(n.to_le_bytes());
        }
    }
    out.extend(0x6474_e551u32.to_le_bytes()); // PT_GNU_STACK, RW
    out.extend(6u32.to_le_bytes());
    out.extend([0; 48]);
    for (at, data, _, _) in image.parts() {
        if !data.is_empty() {
            out.resize(*at as usize, 0);
            out.extend(data);
        }
    }
    out
}
