//! From a checked program to machine code, and to a file on disk.
use crate::{
    Options, failure,
    ir::{self, Host, Module, Op, Src, eval},
    link::Image,
    program::Program,
    syntax::{Error, Result},
    temp::{Temp, sweep},
};
use std::{fs, io, path::Path};

pub fn io_error(e: io::Error) -> Error {
    failure("E_IO", e.to_string())
}

/// The targets of `--target` besides this computer.
pub const TARGETS: [&str; 5] = [
    "linux-x64",
    "linux-arm64",
    "macos-x64",
    "macos-arm64",
    "wasm32-wasi",
];

pub fn linux_x64(target: &str) -> bool {
    linux(target) && !arm(target)
}

fn linux(target: &str) -> bool {
    matches!(target, "linux-x64" | "linux-arm64")
        || (target == "host"
            && cfg!(all(
                target_os = "linux",
                any(target_arch = "aarch64", target_arch = "x86_64")
            )))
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
        || (target == "host" && cfg!(target_arch = "aarch64"))
}

/// The register program, without work that its result does not need.
fn module(p: &Program, opt: &Options) -> Result<Module> {
    let windows = cfg!(all(windows, target_arch = "x86_64")) && opt.target == "host";
    if p.windows && !windows {
        return Err(failure(
            "E_PLATFORM",
            "selected platform features require Windows 10 or later",
        ));
    }
    if !windows && !linux(&opt.target) && !mac(&opt.target) && opt.target != "wasm32-wasi" {
        return Err(failure("E_BACKEND", "no code generator for this computer"));
    }
    let mut m = match &p.module {
        Some(Ok(m)) => m.clone(),
        Some(Err(u)) => return Err(u.error("E_BACKEND")),
        None => return Err(failure("E_BACKEND", "nothing to run")),
    };
    if !windows {
        // Without threads the program runs the parts of a parallel call.
        for op in m.funcs.iter_mut().flat_map(|f| &mut f.ops) {
            if let Op::Host { h, .. } = op
                && *h == Host::Release
                && (!linux(&opt.target) || arm(&opt.target))
            {
                *h = Host::Zero;
            }
            if let Op::Host {
                h: Host::Parts(_),
                d,
                ..
            } = op
            {
                let (d, s) = (d[0], Src::K(0));
                *op = Op::Set { d, s };
            }
        }
    }
    ir::opt::optimize(&mut m);
    Ok(m)
}

/// A program that only writes what a short program without input does. Traps
/// and long runs keep the usual path.
fn known(p: &Program, opt: &Options) -> Option<Module> {
    let Some(Ok(m)) = &p.module else { return None };
    if !p.closed {
        return None;
    }
    let limits = eval::Limits {
        fuel: 200_000,
        output: 65536,
        storage: 1 << 20,
    };
    let o = eval::run(m, m.entry, &[], &[], &limits);
    let eval::End::Exit(status) = o.end else {
        return None;
    };
    let len = o.out.len() as u64;
    if !o.err.is_empty() || opt.max_output.is_some_and(|most| len > most) {
        return None;
    }
    let mut ops = Vec::new();
    if len != 0 {
        ops.push(Op::Addr {
            d: 0,
            at: 0,
            data: true,
        });
        ops.push(Op::Host {
            h: Host::Write,
            args: [Src::K(1), Src::R(0), Src::K(len)].into(),
            d: [].into(),
        });
    }
    ops.push(Op::Ret {
        v: [Src::K(status as u64)].into(),
    });
    Some(Module {
        funcs: vec![ir::Func {
            ops,
            returns: vec![crate::types::I32],
            ..ir::Func::default()
        }],
        regs: vec![crate::types::U64],
        data: o.out,
        ..Module::default()
    })
}

fn image(m: &Module, buffered: bool, opt: &Options, popcnt: bool) -> Result<Image> {
    let config = ir::x64::Config {
        max_output: opt.max_output,
        buffered,
        linux: linux(&opt.target),
        mac: mac(&opt.target),
        popcnt,
    };
    if arm(&opt.target) {
        ir::arm64::compile(m, opt.max_output).and_then(|code| crate::link::arm(code, config.linux))
    } else {
        ir::x64::compile(m, &config)
    }
    .ok_or_else(|| failure("E_LIMIT", "the program needs too much stack"))
}

fn popcnt() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("popcnt");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// For a run in this process, with all instructions of this computer.
pub fn generate(p: &Program, opt: &Options) -> Result<Image> {
    image(&module(p, opt)?, p.buffered, opt, popcnt())
}

/// Returns the size of the file, whether it was there before, and how the
/// program was made.
pub fn build(p: &Program, dest: &Path, opt: &Options) -> Result<(u64, bool, &'static str)> {
    let known = match opt.backend.as_str() {
        "fast" => None,
        _ => known(p, opt),
    };
    let (m, buffered, kind) = match known {
        Some(m) => (m, false, "direct"),
        None if opt.backend == "direct" => {
            let text = "direct requires a short program without input and traps";
            return Err(failure("E_BACKEND", text));
        }
        None => (module(p, opt)?, p.buffered, "fast"),
    };
    let bytes = if opt.target == "wasm32-wasi" {
        ir::wasm::compile(&m, opt.max_output)
    } else {
        let image = image(&m, buffered, opt, opt.native && popcnt())?;
        if linux(&opt.target) {
            crate::elf::file(&image, arm(&opt.target))
        } else if mac(&opt.target) {
            crate::macho::file(&image, arm(&opt.target))
        } else {
            image.file(p.gui)
        }
    };
    let len = bytes.len() as u64;
    // Writing would start another scan by a virus scanner.
    let same = |file: fs::File| {
        file.metadata().is_ok_and(|d| d.len() == len) && fs::read(dest).is_ok_and(|b| b == bytes)
    };
    if !opt.fresh && fs::File::open(dest).is_ok_and(same) {
        return Ok((len, true, kind));
    }
    let dir = dest
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(io_error)?;
    sweep(dir);
    let tmp = Temp::file(dir, &bytes).map_err(io_error)?;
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
    Ok((len, false, kind))
}
