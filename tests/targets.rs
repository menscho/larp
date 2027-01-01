use std::{fs, process::Command};

fn build(target: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("app");
    let out = Command::new(env!("CARGO_BIN_EXE_larp"))
        .env("LARP_ZIG", dir.path().join("missing"))
        .args([
            "build",
            "examples/lf.larp",
            "--target",
            target,
            "--fresh",
            "-o",
        ])
        .arg(&dest)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&dest).unwrap().permissions().mode();
        assert_ne!(mode & 0o100, 0);
        assert_eq!(mode & 0o111, (mode & 0o444) >> 2);
    }
    fs::read(dest).unwrap()
}

#[test]
fn static_elf() {
    let b = build("linux-x64");
    assert!(b.len() <= 5 * 1024, "{} bytes", b.len());
    assert_eq!(&b[..7], b"\x7fELF\x02\x01\x01");
    let word = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    assert_eq!(word(32), 64);
    assert_eq!(b[56], 4);
    let (mut offset, mut page) = (0, 0);
    for (i, flags) in [5, 4, 6, 6].into_iter().enumerate() {
        let p = 64 + i * 56;
        assert_eq!(word(p) >> 32, flags);
        if i == 3 {
            assert_eq!(word(p) as u32, 0x6474_e551);
            continue;
        }
        assert_eq!(word(p) as u32, 1);
        assert_eq!(word(p + 8) % 4096, word(p + 16) % 4096);
        assert_eq!(word(p + 8), offset);
        assert!(word(p + 16) >= page);
        offset += word(p + 32);
        page = (word(p + 16) + word(p + 40)).next_multiple_of(4096);
        if i == 0 {
            assert!((word(p + 16)..word(p + 16) + word(p + 32)).contains(&word(24)));
        }
        if i == 2 {
            assert!(word(p + 40) >= word(p + 32) + 65536);
        }
    }
    assert_eq!(offset, b.len() as u64);
}

#[test]
fn wasi_command() {
    let b = build("wasm32-wasi");
    assert_eq!(&b[..8], b"\0asm\x01\0\0\0");
    for name in [
        "wasi_snapshot_preview1",
        "fd_read",
        "fd_write",
        "_start",
        "memory",
    ] {
        assert!(b.windows(name.len()).any(|s| s == name.as_bytes()));
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn linux_host_builds_elf_and_runs_without_a_file() {
    assert_eq!(build("host"), build("linux-x64"));
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let out = Command::new(env!("CARGO_BIN_EXE_larp"))
        .env("TMPDIR", &missing)
        .env("CC", &missing)
        .env("LARP_ZIG", &missing)
        .args(["run", "examples/hello.larp"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"larp\n144\n");
    assert!(out.stderr.is_empty());
}
