//! Only for data embedded by build.rs. Every stream is checked at build time.
pub fn unpack(data: &[u8]) -> Vec<u8> {
    let len = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
    let mut out = Vec::with_capacity(len);
    let mut i = 4;
    while i < data.len() {
        let tag = data[i] as usize;
        i += 1;
        if tag < 128 {
            out.extend_from_slice(&data[i..i + tag + 1]);
            i += tag + 1;
        } else {
            let back = u16::from_le_bytes([data[i], data[i + 1]]) as usize;
            i += 2;
            let start = out.len() - back;
            for k in start..start + (tag - 128) + 4 {
                out.push(out[k]);
            }
        }
    }
    assert_eq!(out.len(), len);
    out
}

#[test]
fn literals_and_overlapping_back_references() {
    let data = [10, 0, 0, 0, 1, b'a', b'b', 131, 2, 0, 0, b'!'];
    assert_eq!(unpack(&data), b"ababababa!");
    assert!(unpack(&[0; 4]).is_empty());
}
