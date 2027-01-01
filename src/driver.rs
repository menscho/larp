use crate::types::*;
use crate::{
    failure,
    program::Program,
    syntax::{Error, Result},
};
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
};

pub fn io_error(e: io::Error) -> Error {
    failure("E_IO", e.to_string())
}

fn zig_path() -> std::ffi::OsString {
    if let Some(p) = env::var_os("LARP_ZIG") {
        return p;
    }
    if cfg!(windows)
        && let Some(path) = env::var_os("PATH")
        && let Some(p) = env::split_paths(&path)
            .filter(|d| d.is_absolute())
            .map(|dir| dir.join("zig.exe"))
            .find(|p| p.is_file())
    {
        return p.into_os_string();
    }
    "zig".into()
}

/// Compile without the driver around Clang and link here. Both the options and
/// the linker cover only plain console programs. None selects the full driver.
#[cfg(all(windows, target_arch = "x86_64"))]
fn compile(p: &Program, zig: &Path, small: bool) -> Option<Vec<u8>> {
    let mut child = Command::new(zig)
        .args([
            "clang",
            "-cc1",
            "-triple",
            "x86_64-unknown-windows-gnu",
            "-emit-obj",
            "-disable-free",
            "-mrelocation-model",
            "pic",
            "-pic-level",
            "2",
            "-mframe-pointer=none",
            "-ffp-contract=off",
            "-std=c11",
            "-fms-extensions",
            "-ffreestanding",
            "-DNDEBUG",
            "-nostdsysteminc",
            "-internal-isystem",
        ])
        .arg(zig.parent()?.join("lib/include"))
        .args([
            "-target-cpu",
            "x86-64",
            "-tune-cpu",
            "generic",
            "-funwind-tables=2",
        ])
        .args(if small {
            &["-Oz", "-DLARP_SMALL"][..]
        } else {
            &["-O2", "-vectorize-loops", "-vectorize-slp"]
        })
        .args(["-x", "c", "-", "-o", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // The compiler reads its whole input before it writes the object.
    let fed = child.stdin.take()?.write_all(p.c.as_bytes());
    let out = child.wait_with_output().ok()?;
    if fed.is_err() || !out.status.success() {
        return None;
    }
    let object = crate::link::Object::parse(&out.stdout)?;
    Some(crate::link::link(&[object], "mainCRTStartup")?.file(false))
}

/// Machine code from the built-in generator. It covers console programs, and
/// trades some speed of the result for a build without external tools.
#[cfg(all(windows, target_arch = "x86_64"))]
fn module<'a>(p: &'a Program, opt: &crate::Options) -> Result<&'a crate::ir::Module> {
    let no = |why: String| failure("E_BACKEND", format!("fast does not support {why}"));
    let m = match &p.module {
        Some(Ok(m)) => m,
        Some(Err(u)) => {
            let at = crate::syntax::Span {
                start: u.at,
                end: u.at,
            };
            return Err(at.err("E_BACKEND", format!("fast does not support '{}'", u.op)));
        }
        None => return Err(no("this program".into())),
    };
    if opt.native || opt.small {
        return Err(no("--native or --opt size".into()));
    }
    // Flags take whole bytes here, so check the limit again.
    if opt
        .storage
        .is_some_and(|limit| u64::from(m.storage) > limit)
        || m.storage > 256 << 20
    {
        return Err(no(format!("{} bytes of storage", m.storage)));
    }
    Ok(m)
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub fn generate(p: &Program, opt: &crate::Options, here: bool) -> Result<crate::link::Image> {
    let m = module(p, opt)?;
    let config = crate::ir::x64::Config {
        max_output: opt.max_output,
        linux: opt.target == "linux-x64",
        popcnt: here && std::arch::is_x86_feature_detected!("popcnt"),
    };
    crate::ir::x64::compile(m, &config)
        .ok_or_else(|| failure("E_BACKEND", "fast does not support this much stack"))
}

/// Replace the output in one step, so that it is never partly written.
fn publish(dir: &Path, dest: &Path, image: &[u8]) -> io::Result<()> {
    let mut file = scratch().tempfile_in(dir)?;
    file.write_all(image)?;
    // A virus scanner or the last run can hold the old file for a moment.
    let mut wait = 1;
    loop {
        match file.persist(dest) {
            Ok(_) => return Ok(()),
            Err(e) if matches!(e.error.raw_os_error(), Some(5 | 32)) && wait < 200 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
                file = e.file;
            }
            Err(e) => return Err(e.error),
        }
    }
}

fn scratch() -> tempfile::Builder<'static, 'static> {
    // The process id tells a later build whether the owner is gone.
    static PREFIX: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| format!(".larp-{}-", std::process::id()));
    let mut b = tempfile::Builder::new();
    b.prefix(PREFIX.as_str());
    b
}

/// Remove what an interrupted build left beside the output.
fn sweep(dir: &Path) {
    let Ok(items) = fs::read_dir(dir) else { return };
    for item in items.flatten() {
        let name = item.file_name();
        let owner = name
            .to_str()
            .and_then(|s| s.strip_prefix(".larp-")?.split_once('-')?.0.parse().ok());
        if owner.is_some_and(|pid| !alive(pid)) {
            let _ = fs::remove_file(item.path()).or_else(|_| fs::remove_dir_all(item.path()));
        }
    }
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }
    // SYNCHRONIZE only. A process that cannot be opened for lack of rights
    // still exists, and error 87 says that there is none.
    unsafe {
        let handle = OpenProcess(0x10_0000, 0, pid);
        if handle == 0 {
            return io::Error::last_os_error().raw_os_error() != Some(87);
        }
        let running = WaitForSingleObject(handle, 0) != 0;
        CloseHandle(handle);
        running
    }
}
#[cfg(not(windows))]
fn alive(pid: u32) -> bool {
    !cfg!(target_os = "linux") || Path::new(&format!("/proc/{pid}")).exists()
}

pub fn build(
    p: &Program,
    dest: &Path,
    opt: &crate::Options,
    _reuse: bool,
    fast: bool,
) -> Result<(u64, bool, &'static str)> {
    let (small, native) = (opt.small, opt.native);
    let cross = opt.target != "host";
    let windows = cfg!(windows) && !cross;
    if !windows && (p.crypto || p.ui || p.features & WINDOWS != 0) {
        return Err(failure(
            "E_PLATFORM",
            "selected platform features require Windows 10 or later",
        ));
    }
    let zig = cross || cfg!(windows) || env::var_os("LARP_ZIG").is_some();
    let mut cc = if zig {
        let mut cmd = Command::new(zig_path());
        cmd.arg("cc");
        cmd
    } else {
        Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
    };
    cc.args([
        "-std=c11",
        "-ffp-contract=off",
        "-fno-math-errno",
        if small && zig {
            "-Oz"
        } else if small {
            "-Os"
        } else {
            "-O3"
        },
    ]);
    if cross {
        let target = match opt.target.as_str() {
            "linux-x64" => "x86_64-linux-musl",
            "macos-arm64" => "aarch64-macos",
            "macos-x64" => "x86_64-macos",
            "wasm32-wasi" => "wasm32-wasi",
            _ => unreachable!(),
        };
        cc.args(["-target", target, "-s"]);
    }
    if small {
        cc.arg("-DLARP_SMALL");
    }
    if native {
        cc.arg("-march=native");
    } else if zig {
        cc.arg("-mcpu=baseline");
    }
    if windows {
        cc.args([
            "-fms-extensions",
            "-DLARP_WINDOWS_LINK",
            "-nostdlib",
            "-ffreestanding",
            "-fno-stack-protector",
            "-s",
            if p.gui {
                "-Wl,--subsystem,windows"
            } else {
                "-Wl,--subsystem,console"
            },
            "-Wl,--entry,mainCRTStartup",
            "-lkernel32",
        ]);
        if p.features & WINDOWS != 0 {
            let zig = std::path::PathBuf::from(cc.get_program());
            let lib = env::var_os("ZIG_LIB_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| zig.parent().unwrap_or(Path::new(".")).join("lib"));
            cc.arg("-isystem")
                .arg(lib.join("libc/include/any-windows-any"));
        }
        if p.crypto {
            cc.arg("-lbcrypt");
        }
        for (flag, lib) in [
            (HTTP, "-lwinhttp"),
            (PACK, "-lcabinet"),
            (KEYS, "-ladvapi32"),
        ] {
            if p.features & flag != 0 {
                cc.arg(lib);
            }
        }
        if p.features & DESKTOP != 0 {
            cc.args([
                "-lcomctl32",
                "-lgdi32",
                "-lshell32",
                "-lcomdlg32",
                "-luxtheme",
                "-ldwmapi",
            ]);
        }
        if p.features & GPU != 0 {
            cc.arg("-ld2d1");
        }
        if p.ui {
            cc.arg("-luser32");
        }
    } else if cfg!(target_os = "linux") {
        cc.arg("-s");
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    let direct = windows
        && p.constant.is_some()
        && matches!(opt.backend.as_str(), "auto" | "direct")
        && (opt.backend == "direct" || env::var_os("LARP_ZIG").is_none());
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    let direct = false;
    if opt.backend == "direct" && !direct {
        return Err(failure(
            "E_BACKEND",
            "direct requires a closed Windows x64 constant-output program",
        ));
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    let linux = opt.target == "linux-x64" && opt.backend == "auto";
    #[cfg(all(windows, target_arch = "x86_64"))]
    let fast = if opt.target == "wasm32-wasi" && opt.backend == "auto" {
        module(p, opt)
            .ok()
            .map(|m| crate::ir::wasm::compile(m, opt.max_output))
    } else if linux || fast && windows && !direct {
        match generate(p, opt, false) {
            Err(e) if opt.backend == "fast" => return Err(e),
            image => image.ok().map(|image| {
                if linux {
                    crate::elf::file(image)
                } else {
                    image.file(false)
                }
            }),
        }
    } else {
        None
    };
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    if fast && opt.backend == "fast" {
        return Err(failure("E_BACKEND", "fast requires Windows x64"));
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    let kind = if direct {
        "direct"
    } else if fast.is_some() {
        "fast"
    } else {
        "cc"
    };
    #[cfg(all(windows, target_arch = "x86_64"))]
    let cache = _reuse
        .then(|| crate::build_cache::Index::open(&p.c, &cc, native, kind))
        .flatten();
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some(len) = cache.as_ref().and_then(|index| index.hit(dest)) {
        return Ok((len, true, kind));
    }
    let dir = dest
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(io_error)?;
    sweep(dir);
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        // A custom or native build, and anything beyond console services,
        // takes the full driver.
        let plain = windows && !native && !p.ui && p.features & WINDOWS == 0;
        let image = if direct {
            let (payload, status) = p.constant.as_ref().unwrap();
            Some(crate::direct::image(payload, *status))
        } else if let Some(image) = fast {
            Some(image)
        } else if plain && env::var_os("LARP_ZIG").is_none() && env::var_os("ZIG_LIB_DIR").is_none()
        {
            compile(p, Path::new(cc.get_program()), small)
        } else {
            None
        };
        if let Some(image) = image {
            publish(dir, dest, &image).map_err(io_error)?;
            if let Some(index) = cache {
                index.remember(&image);
            }
            return Ok((image.len() as u64, false, kind));
        }
    }
    // Compile beside the destination, then atomically replace it only on success.
    let tmp = scratch().tempdir_in(dir).map_err(io_error)?;
    let work = tmp.path().canonicalize().map_err(io_error)?;
    let src = work.join("unit.c");
    let exe = work.join(format!("unit{}", env::consts::EXE_SUFFIX));
    fs::write(&src, &p.c).map_err(io_error)?;
    #[cfg(windows)]
    if p.ui && !small {
        let styles = work.join("ui.res");
        fs::write(&styles, include_bytes!(concat!(env!("OUT_DIR"), "/ui.res")))
            .map_err(io_error)?;
        cc.arg(styles);
    }
    if zig {
        // Zig otherwise retains a unique unit.obj for every random source
        // path. Reuse its shared library cache, discard only our own objects.
        cc.env("ZIG_LOCAL_CACHE_DIR", work.join("objects"));
    }
    let output = cc.arg(&src).arg("-o").arg(&exe).output().map_err(|e| {
        failure(
            "E_BACKEND",
            format!(
                "cannot start {}: {e}",
                if zig {
                    "zig cc (set LARP_ZIG)"
                } else {
                    "cc (set CC)"
                }
            ),
        )
    })?;
    if !output.status.success() {
        return Err(failure(
            "E_BACKEND",
            String::from_utf8_lossy(&output.stderr).trim(),
        ));
    }
    #[cfg(windows)]
    let mut image = fs::read(&exe).map_err(io_error)?;
    #[cfg(windows)]
    if windows && crate::pe::compact(&mut image) {
        fs::write(&exe, &image).map_err(io_error)?;
    }
    let len = fs::metadata(&exe).map_err(io_error)?.len();
    fs::rename(&exe, dest).map_err(io_error)?;
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some(index) = cache {
        index.remember(&image);
    }
    Ok((len, false, "cc"))
}
