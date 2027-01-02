//! Time a generated program over several fresh runs of the same executable.
use crate::{
    Options, driver, failure,
    json::{Value, json},
    program::Program,
    syntax::Result,
    temp::Temp,
};
use std::{
    env,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};

/// One run of the program. Cycles and peak memory exist on Windows only.
struct Sample {
    ms: f64,
    #[cfg(windows)]
    cycles: u64,
    #[cfg(windows)]
    peak: u64,
    bytes: usize,
    hash: u32,
}

/// FNV-1a over stdout, so a changed result shows up in the report.
fn hash(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

fn median_f64(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

#[cfg(windows)]
fn median_u64(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        v[n / 2 - 1] + (v[n / 2] - v[n / 2 - 1]) / 2
    }
}

/// Process cycles and peak working set in KiB of a child that has ended. The
/// handle of a finished process still answers these until it is closed.
#[cfg(windows)]
fn measure(child: &std::process::Child) -> (u64, u64) {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct MemoryCounters {
        cb: u32,
        _page_faults: u32,
        peak_working_set: usize,
        _working_set: usize,
        _quota_peak_paged_pool: usize,
        _quota_paged_pool: usize,
        _quota_peak_non_paged_pool: usize,
        _quota_non_paged_pool: usize,
        _pagefile: usize,
        _peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryProcessCycleTime(process: isize, cycles: *mut u64) -> i32;
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, cb: u32) -> i32;
    }
    let handle = child.as_raw_handle() as isize;
    let mut cycles = 0u64;
    let mut mem = MemoryCounters {
        cb: std::mem::size_of::<MemoryCounters>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = QueryProcessCycleTime(handle, &mut cycles);
        let _ = GetProcessMemoryInfo(handle, &mut mem, mem.cb);
    }
    (cycles, mem.peak_working_set as u64 / 1024)
}

/// One round with empty stdin. Both pipes are drained at once, or a full pipe
/// would stop the program and be measured.
fn once(exe: &Path, args: &[String]) -> Result<Sample> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = cmd.spawn().map_err(driver::io_error)?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let read = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(o) = &mut out {
            let _ = o.read_to_end(&mut bytes);
        }
        bytes
    });
    let drain = std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(e) = &mut err {
            let _ = e.by_ref().take(4096).read_to_end(&mut kept);
            let _ = std::io::copy(e, &mut std::io::sink());
        }
        kept
    });
    let status = child.wait().map_err(driver::io_error)?;
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    #[cfg(windows)]
    let (cycles, peak) = measure(&child);
    let bytes = read.join().unwrap_or_default();
    let kept = drain.join().unwrap_or_default();
    let exit = i64::from(status.code().unwrap_or(1));
    if exit != 0 {
        let text = String::from_utf8_lossy(&kept);
        let text = text.trim();
        let msg = if text.is_empty() {
            format!("program exited with status {exit}")
        } else {
            format!("program exited with status {exit}: {text}")
        };
        return Err(failure("E_BENCH", msg));
    }
    Ok(Sample {
        ms,
        #[cfg(windows)]
        cycles,
        #[cfg(windows)]
        peak,
        bytes: bytes.len(),
        hash: hash(&bytes),
    })
}

fn num(ms: f64) -> Value {
    Value::Other(format!("{ms:.3}").into())
}

/// Build for this computer and time the rounds after the warmup runs.
pub fn run(p: &Program, opt: &Options) -> Result<i32> {
    if let Some(Ok(m)) = &p.module
        && m.reads()
    {
        return Err(failure(
            "E_BENCH",
            "the program reads stdin, which bench leaves empty; benchmark a self-contained program",
        ));
    }
    let tmp = Temp::folder(&env::temp_dir()).map_err(driver::io_error)?;
    let exe = tmp.path().join(format!("bench{}", env::consts::EXE_SUFFIX));
    // Always generated code: a stored result would only time a write.
    let build = Options {
        target: "host".into(),
        backend: "fast".into(),
        max_output: opt.max_output,
        ..Default::default()
    };
    let (_, _, backend) = driver::build(p, &exe, &build)?;
    let rounds = opt.rounds.unwrap_or(5);
    let warmup = opt.warmup.unwrap_or(1);
    for _ in 0..warmup {
        once(&exe, &opt.args)?;
    }
    let mut samples = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        samples.push(once(&exe, &opt.args)?);
    }
    let mut ms: Vec<f64> = samples.iter().map(|s| s.ms).collect();
    let med = median_f64(&mut ms);
    let min = samples.iter().map(|s| s.ms).fold(f64::INFINITY, f64::min);
    let max = samples
        .iter()
        .map(|s| s.ms)
        .fold(f64::NEG_INFINITY, f64::max);
    let first = &samples[0];
    #[cfg(windows)]
    let mut cycles: Vec<u64> = samples.iter().map(|s| s.cycles).collect();
    #[cfg(windows)]
    let peak = samples.iter().map(|s| s.peak).max().unwrap_or(0);
    #[cfg(windows)]
    let (med_cycles, peak_json) = (json!({"median":median_u64(&mut cycles)}), json!(peak));
    #[cfg(not(windows))]
    let (med_cycles, peak_json) = (Value::Null, Value::Null);
    if opt.json {
        let wall = json!({"median":num(med),"min":num(min),"max":num(max)});
        println!(
            "{}",
            json!({"ok":true,"file":opt.file,"rounds":rounds,"warmup":warmup,
                "backend":backend,"wall_ms":wall,"cycles":med_cycles,"peak_kib":peak_json,
                "exit":0u64,"out_bytes":first.bytes,"out_hash":format!("{:08x}", first.hash),
                "version":env!("CARGO_PKG_VERSION")})
        );
    } else {
        let tail = format!("exit 0, out {} bytes {:08x}", first.bytes, first.hash);
        #[cfg(windows)]
        println!(
            "bench {}: {med:.1} ms median ({min:.1} min, {max:.1} max), {} cycles, {peak} KiB peak, {tail}",
            opt.file,
            median_u64(&mut cycles)
        );
        #[cfg(not(windows))]
        println!(
            "bench {}: {med:.1} ms median ({min:.1} min, {max:.1} max), {tail}",
            opt.file
        );
    }
    Ok(0)
}
