use crate::types::*;
use crate::{
    failure,
    program::Program,
    syntax::{Error, Result},
    temp::{Temp, sweep},
};
use std::{env, fs, io, path::Path, process::Command};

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
    use std::{io::Write, process::Stdio};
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
    Some(crate::link::link(&[object], "mainCRTStartup", false)?.file(false))
}

/// Machine code from the built-in generator. It covers console programs, and
/// trades some speed of the result for a build without external tools.
fn module(p: &Program, opt: &crate::Options) -> Result<crate::ir::Module> {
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
    let mut m = m.clone();
    crate::ir::opt::optimize(&mut m);
    Ok(m)
}

fn mac(target: &str) -> bool {
    matches!(target, "macos-arm64" | "macos-x64")
        || (target == "host"
            && cfg!(all(
                target_os = "macos",
                any(target_arch = "aarch64", target_arch = "x86_64")
            )))
}
fn arm(target: &str) -> bool {
    matches!(target, "linux-arm64" | "macos-arm64")
        || (target == "host"
            && cfg!(all(
                target_arch = "aarch64",
                any(target_os = "linux", target_os = "macos")
            )))
}
fn linux(target: &str) -> bool {
    matches!(target, "linux-x64" | "linux-arm64")
        || (target == "host"
            && cfg!(all(
                target_os = "linux",
                any(target_arch = "aarch64", target_arch = "x86_64")
            )))
}

fn platform(p: &Program, windows: bool) -> Result<()> {
    if !windows && (p.crypto || p.ui || p.features & WINDOWS != 0) {
        return Err(failure(
            "E_PLATFORM",
            "selected platform features require Windows 10 or later",
        ));
    }
    Ok(())
}

pub fn generate(p: &Program, opt: &crate::Options, popcnt: bool) -> Result<crate::link::Image> {
    platform(p, cfg!(windows) && opt.target == "host")?;
    let m = module(p, opt)?;
    let config = crate::ir::x64::Config {
        max_output: opt.max_output,
        buffered: p.buffered,
        linux: linux(&opt.target),
        mac: mac(&opt.target),
        popcnt,
    };
    if arm(&opt.target) {
        crate::ir::arm64::compile(&m, opt.max_output)
            .and_then(|code| crate::link::arm(code, config.linux))
    } else {
        crate::ir::x64::compile(&m, &config)
    }
    .ok_or_else(|| failure("E_BACKEND", "fast does not support this much stack"))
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
    platform(p, windows)?;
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
            "linux-arm64" => "aarch64-linux-musl",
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
        && match opt.backend.as_str() {
            "auto" => env::var_os("LARP_ZIG").is_none(),
            "direct" => true,
            _ => false,
        };
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    let direct = false;
    if opt.backend == "direct" && !direct {
        return Err(failure(
            "E_BACKEND",
            "direct requires a closed Windows x64 constant-output program",
        ));
    }
    let linux = linux(&opt.target);
    let arm = arm(&opt.target);
    let mac = mac(&opt.target);
    if fast
        && opt.backend == "fast"
        && !linux
        && !mac
        && !cfg!(all(windows, target_arch = "x86_64"))
    {
        return Err(failure(
            "E_BACKEND",
            "fast requires Windows x64, Linux or macOS",
        ));
    }
    let auto = (linux || mac) && opt.backend == "auto" && (cross || !opt.tuned);
    let fast = if opt.target == "wasm32-wasi" && opt.backend == "auto" {
        module(p, opt)
            .ok()
            .map(|m| crate::ir::wasm::compile(&m, opt.max_output))
    } else if auto || fast && (linux || mac || windows) && !direct {
        match generate(p, opt, false) {
            Err(e) if opt.backend == "fast" => return Err(e),
            image => image.ok().map(|image| {
                if linux {
                    crate::elf::file(&image, arm)
                } else if mac {
                    crate::macho::file(&image, arm)
                } else {
                    image.file(p.gui)
                }
            }),
        }
    } else {
        None
    };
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
    let image = {
        let plain = windows && !native && !p.ui && p.features & WINDOWS == 0;
        if direct {
            let (payload, status) = p.constant.as_ref().unwrap();
            Some(crate::direct::image(payload, *status))
        } else if fast.is_none()
            && plain
            && env::var_os("LARP_ZIG").is_none()
            && env::var_os("ZIG_LIB_DIR").is_none()
        {
            compile(p, Path::new(cc.get_program()), small)
        } else {
            fast
        }
    };
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    let image = fast;
    if let Some(image) = image {
        let tmp = Temp::file(dir, &image).map_err(io_error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Grant execute only where the umask allowed read access.
            let mut perms = fs::metadata(tmp.path()).map_err(io_error)?.permissions();
            let mode = perms.mode();
            perms.set_mode(mode | ((mode & 0o444) >> 2));
            fs::set_permissions(tmp.path(), perms).map_err(io_error)?;
        }
        tmp.persist(dest).map_err(io_error)?;
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Some(index) = cache {
            index.remember(&image);
        }
        return Ok((image.len() as u64, false, kind));
    }
    // Compile beside the destination, then atomically replace it only on success.
    let tmp = Temp::folder(dir).map_err(io_error)?;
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
