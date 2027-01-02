use std::{env, fs, path::PathBuf};

// Win32 .res entries with ordinal type and name. The initial empty
// entry identifies a 32-bit resource file. Contents are DWORD-aligned.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for word in [
        0xffff,
        kind,
        0xffff,
        id,
        0,
        0,
        if kind == 0 { 0 } else { 0x1030 },
        0,
        0,
        0,
        0,
        0,
    ] {
        out.extend(word.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn main() {
    println!("cargo:rerun-if-changed=assets/larp.ico");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    // macOS runs a temporary signed executable.
    println!("cargo:rustc-check-cfg=cfg(larp_jit)");
    println!("cargo:rustc-check-cfg=cfg(larp_static_start)");
    if matches!(
        (os.as_str(), arch.as_str()),
        ("windows" | "linux", "x86_64") | ("linux", "aarch64")
    ) {
        println!("cargo:rustc-cfg=larp_jit");
    }
    if os != "windows" {
        return;
    }
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    let ico = include_bytes!("assets/larp.ico");
    assert_eq!(&ico[..4], &[0, 0, 1, 0]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    for id in 1..=count {
        let pos = 6 + 16 * usize::from(id - 1);
        let entry = &ico[pos..pos + 16];
        let n = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        resource(&mut res, 3, id, &ico[offset..offset + n]);
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    resource(&mut res, 14, 1, &group);
    let file = dest.join("larp.res");
    fs::write(&file, res).unwrap();
    println!("cargo:rustc-link-arg-bin=larp={}", file.display());
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=larp=/STACK:8388608");
        // Debug builds unwind and need the real CRT and its exception handlers.
        if env::var("PROFILE").as_deref() == Ok("release") {
            println!("cargo:rustc-cfg=larp_static_start");
            println!("cargo:rustc-link-arg-bin=larp=/ENTRY:start");
            println!("cargo:rustc-link-arg-bin=larp=/SUBSYSTEM:CONSOLE");
        } else {
            println!("cargo:rustc-link-arg-bin=larp=/DEFAULTLIB:libcpmt.lib");
        }
        // Carry the few C functions that std needs. The redistributable may be
        // missing, and loading its libraries is a third of the start time.
        for lib in ["msvcrt", "vcruntime", "ucrt"] {
            println!("cargo:rustc-link-arg-bin=larp=/NODEFAULTLIB:{lib}.lib");
        }
        for lib in ["libcmt", "libvcruntime", "libucrt"] {
            println!("cargo:rustc-link-arg-bin=larp=/DEFAULTLIB:{lib}.lib");
        }
    }
}
