use std::{env, fs, path::PathBuf};
#[path = "src/unpack.rs"]
mod unpack;

// Literal runs of 1..128 bytes or a copy of 4..131 bytes from the last 64 KiB.
fn pack(src: &[u8]) -> Vec<u8> {
    let mut out = (src.len() as u32).to_le_bytes().to_vec();
    let mut recent = vec![usize::MAX; 65536];
    let mut prev = vec![usize::MAX; src.len()];
    let mut next = 0;
    for (i, bytes) in src.windows(4).enumerate() {
        let word = u32::from_le_bytes(bytes.try_into().unwrap());
        let slot = (word.wrapping_mul(2654435761) >> 16) as usize;
        prev[i] = std::mem::replace(&mut recent[slot], i);
        if i < next {
            continue;
        }
        let end = (i + 131).min(src.len());
        let mut j = prev[i];
        let mut best = (3, 0);
        for _ in 0..32 {
            if j == usize::MAX || i - j > 65535 {
                break;
            }
            let n = src[i..end]
                .iter()
                .zip(&src[j..])
                .take_while(|(a, b)| a == b)
                .count();
            if n > best.0 {
                best = (n, i - j);
                if i + n == end {
                    break;
                }
            }
            j = prev[j];
        }
        if best.0 >= 4 {
            literals(&mut out, &src[next..i]);
            out.push((128 + best.0 - 4) as u8);
            out.extend_from_slice(&(best.1 as u16).to_le_bytes());
            next = i + best.0;
        }
    }
    literals(&mut out, &src[next..]);
    assert_eq!(unpack::unpack(&out), src);
    out
}

fn literals(out: &mut Vec<u8>, bytes: &[u8]) {
    for run in bytes.chunks(128) {
        out.push((run.len() - 1) as u8);
        out.extend_from_slice(run);
    }
}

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
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=src/unpack.rs");
    for file in [
        "src/ir/host.obj",
        "src/ir/linux.obj",
        "src/ir/mac.obj",
        "src/ir/arm.obj",
        "src/ir/system.obj",
        "src/ir/windows.obj",
        "src/ir/host.wasm",
        "docs/card.md",
        "docs/spec.json",
        "std/time.larp",
        "std/file.larp",
        "std/net.larp",
        "std/http.larp",
        "std/sql.larp",
        "std/text.larp",
        "std/collections.larp",
        "std/csv.larp",
        "std/json.larp",
        "std/process.larp",
        "std/linux/net.larp",
        "std/linux/time.larp",
        "std/linux/file.larp",
        "std/linux/http.larp",
    ] {
        let read = |name| {
            println!("cargo:rerun-if-changed={name}");
            fs::read(name).unwrap()
        };
        let mut data = read(file);
        let parts: &[&str] = match file {
            "std/time.larp" | "std/linux/time.larp" => &["std/dates.larp"],
            "std/file.larp" | "std/linux/file.larp" => &["std/read_all.larp"],
            "std/http.larp" => &["std/http_server.larp", "std/http_client.larp"],
            "std/linux/http.larp" => &["std/http_server.larp"],
            _ => &[],
        };
        for part in parts {
            data.push(b'\n');
            data.extend(read(part));
        }
        let path = dest.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, pack(&data)).unwrap();
    }
    println!("cargo:rerun-if-changed=assets/larp.ico");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    // macOS runs a temporary signed executable.
    println!("cargo:rustc-check-cfg=cfg(larp_jit)");
    if matches!(
        (os.as_str(), arch.as_str()),
        ("windows" | "linux", "x86_64") | ("linux", "aarch64")
    ) {
        println!("cargo:rustc-cfg=larp_jit");
    }
    if os != "windows" {
        return;
    }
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
        // Let the CRT initialize thread-local state in every profile.
        println!("cargo:rustc-link-arg-bin=larp=/WX:4210");
        println!("cargo:rustc-link-arg-bin=larp=/DEFAULTLIB:libcpmt.lib");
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
