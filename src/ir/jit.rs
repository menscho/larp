//! Run a linked image inside this process. The program ends the process.
use crate::link::{BASE, Image, RDATA, TEXT};
#[cfg(windows)]
use crate::syntax::{Result, Span};
#[cfg(windows)]
use std::{
    ffi::{CStr, CString, c_void},
    num::NonZero,
    path::Path,
};

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(at: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut u8;
    fn VirtualProtect(at: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn LoadLibraryExA(name: *const i8, file: isize, flags: u32) -> isize;
    fn GetProcAddress(library: isize, name: *const i8) -> usize;
}

/// The address of a system function. Searches the system directory only.
#[cfg(windows)]
pub fn symbol(dll: &CStr, name: &CStr) -> Option<NonZero<usize>> {
    let library = unsafe { LoadLibraryExA(dll.as_ptr().cast(), 0, 0x800) };
    if library == 0 {
        return None;
    }
    NonZero::new(unsafe { GetProcAddress(library, name.as_ptr().cast()) })
}

/// Look for declared functions before anything runs. Only a program that is
/// about to run needs its libraries, in the system or beside its source.
#[cfg(windows)]
pub fn find(natives: &[super::Native], folder: Option<&Path>) -> Result<()> {
    for n in natives {
        let (library, name) = n.parts();
        let span = Span {
            start: n.at.unwrap_or(0),
            end: n.at.unwrap_or(0),
        };
        let text = |s: &str| CString::new(s).unwrap_or_default();
        let dll = text(library);
        // Without its references, a library is only read and runs no code.
        let flags = if folder.is_some() { 0x800 } else { 0x801 };
        let mut at = unsafe { LoadLibraryExA(dll.as_ptr().cast(), 0, flags) };
        if at == 0
            && let Some(near) = folder.and_then(|f| f.join(library).canonicalize().ok())
        {
            let near = text(&near.to_string_lossy());
            at = unsafe { LoadLibraryExA(near.as_ptr().cast(), 0, 8) };
        }
        if at == 0 {
            if folder.is_none() {
                continue;
            }
            let text = format!("cannot load {library} from the system or beside the source");
            return Err(span.err("E_LIBRARY", text));
        }
        let has = |name: &str| unsafe { GetProcAddress(at, text(name).as_ptr().cast()) != 0 };
        if !has(name) {
            let wide = format!("{name}W");
            let hint = if has(&wide) {
                format!(", use {wide}")
            } else {
                String::new()
            };
            let text = format!("{library} has no function '{name}'{hint}");
            return Err(span.err("E_LIBRARY", text));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn command(args: &[String]) -> Vec<u16> {
    let mut line = String::from("larp");
    for arg in args {
        // Backslashes double only in front of a quote.
        line.push_str(" \"");
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '"' {
                line.extend(std::iter::repeat_n('\\', slashes + 1));
            }
            slashes = if c == '\\' { slashes + 1 } else { 0 };
            line.push(c);
        }
        line.extend(std::iter::repeat_n('\\', slashes));
        line.push('"');
    }
    line.encode_utf16().chain([0]).collect()
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
}

/// Returns only when the image cannot be loaded.
pub fn run(image: &Image, args: &[String]) -> Option<std::convert::Infallible> {
    // Threads of the program would get the stack of this process.
    #[cfg(windows)]
    let small = image.stack <= 4 << 20;
    #[cfg(windows)]
    if !small && image.imports.iter().any(|i| i.1 == "CreateThread") {
        return None;
    }
    // Anonymous read/write pages start at zero. Seal code before entering it.
    #[cfg(windows)]
    let base = unsafe { VirtualAlloc(std::ptr::null_mut(), image.size as usize, 0x3000, 4) };
    #[cfg(target_os = "linux")]
    let base = unsafe { mmap(std::ptr::null_mut(), image.size as usize, 3, 0x22, -1, 0) };
    if base.is_null() || base as isize == -1 {
        return None;
    }
    // The linker placed every part, slot and address inside `size` bytes.
    let put = |at: u32, v: u64| unsafe {
        assert!(at as usize + 8 <= image.size as usize);
        base.add(at as usize).cast::<u64>().write_unaligned(v);
    };
    for (at, data, ..) in image.parts() {
        assert!(*at as usize + data.len() <= image.size as usize);
        unsafe {
            base.add(*at as usize)
                .copy_from_nonoverlapping(data.as_ptr(), data.len())
        };
    }
    for at in image.absolute() {
        let old = unsafe { base.add(*at as usize).cast::<u64>().read_unaligned() };
        put(*at, old.wrapping_sub(BASE).wrapping_add(base as u64));
    }
    #[cfg(windows)]
    let command = command(args);
    #[cfg(windows)]
    let start = {
        for (dll, name, at) in &image.imports {
            let (dll, name) = (
                CString::new(dll.as_str()).ok()?,
                CString::new(name.as_str()).ok()?,
            );
            put(*at, symbol(&dll, &name)?.get() as u64);
        }
        if let Some(at) = image.find("host_command") {
            put(at, command.as_ptr() as u64);
        }
        image.entry()
    };
    // Supply argc and argv as on the initial kernel stack. Rust already
    // ignores SIGPIPE, so call start directly, skipping linux_start.
    #[cfg(target_os = "linux")]
    let (start, _strings, _stack) = {
        let strings: Vec<_> = args
            .iter()
            .map(|s| std::ffi::CString::new(s.as_bytes()).ok())
            .collect::<Option<_>>()?;
        let mut stack = vec![args.len() + 1, c"larp".as_ptr() as usize];
        stack.extend(strings.iter().map(|s| s.as_ptr() as usize));
        stack.push(0);
        #[cfg(target_arch = "x86_64")]
        put(image.find("linux_stack")?, stack.as_ptr() as u64);
        (image.find("start")?, strings, stack)
    };
    for (at, _, size, flags) in image.parts() {
        if !matches!(*flags, TEXT | RDATA) {
            continue;
        }
        #[cfg(windows)]
        let ok = unsafe {
            let mode = if *flags == TEXT { 0x20 } else { 2 };
            VirtualProtect(base.add(*at as usize).cast(), *size as usize, mode, &mut 0) != 0
        };
        #[cfg(target_os = "linux")]
        let ok = unsafe {
            let align = if cfg!(target_arch = "aarch64") {
                crate::link::ARM_PAGE
            } else {
                crate::link::PAGE
            };
            let page = at / align * align;
            let mode = if *flags == TEXT { 5 } else { 1 };
            mprotect(base.add(page as usize), (at - page + size) as usize, mode) == 0
        };
        if !ok {
            return None;
        }
    }
    // Both x64 runtimes use the Win64 calling convention and exit the process.
    #[cfg(target_arch = "x86_64")]
    let entry: extern "win64" fn() -> ! = unsafe { std::mem::transmute(base.add(start as usize)) };
    // A Linux program brings the stack for its recursion.
    #[cfg(windows)]
    if !small {
        let deep = std::thread::Builder::new().stack_size(image.stack as usize);
        let run = deep.spawn(move || -> std::convert::Infallible { entry() });
        return run.ok()?.join().ok();
    }
    #[cfg(target_arch = "x86_64")]
    entry();
    #[cfg(target_arch = "aarch64")]
    {
        let entry: extern "C" fn(usize, *const usize) -> ! =
            unsafe { std::mem::transmute(base.add(start as usize)) };
        entry(_stack[0], _stack[1..].as_ptr())
    }
}
