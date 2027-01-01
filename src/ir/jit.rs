//! Run a linked image inside this process. The program ends the process.
use crate::link::{BASE, Image, RDATA, TEXT};
use std::{
    ffi::{CStr, CString, c_void},
    num::NonZero,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(at: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut u8;
    fn VirtualProtect(at: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn LoadLibraryExA(name: *const i8, file: isize, flags: u32) -> isize;
    fn GetProcAddress(library: isize, name: *const i8) -> usize;
}

/// The address of a system function. Searches the system directory only.
pub fn symbol(dll: &CStr, name: &CStr) -> Option<NonZero<usize>> {
    let library = unsafe { LoadLibraryExA(dll.as_ptr().cast(), 0, 0x800) };
    if library == 0 {
        return None;
    }
    NonZero::new(unsafe { GetProcAddress(library, name.as_ptr().cast()) })
}

/// Returns only when the image cannot be loaded. `command` replaces the
/// command line that the program sees and must end with a zero.
pub fn run(image: &Image, command: &[u16]) -> Option<std::convert::Infallible> {
    debug_assert_eq!(command.last(), Some(&0));
    // Threads of the program would get the stack of this process.
    let small = image.stack <= 4 << 20;
    if !small && image.imports.iter().any(|i| i.1 == "CreateThread") {
        return None;
    }
    // Reserve and commit. Untouched pages cost no memory, and all start at zero.
    let base = unsafe { VirtualAlloc(std::ptr::null_mut(), image.size as usize, 0x3000, 4) };
    if base.is_null() {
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
    for (dll, name, at) in &image.imports {
        let (dll, name) = (CString::new(*dll).ok()?, CString::new(name.as_str()).ok()?);
        put(*at, symbol(&dll, &name)?.get() as u64);
    }
    if let Some(at) = image.find("host_command") {
        put(at, command.as_ptr() as u64);
    }
    for (at, _, size, flags) in image.parts() {
        let protect = match *flags {
            TEXT => 0x20,
            RDATA => 2,
            _ => continue,
        };
        let mut old = 0;
        let at = unsafe { base.add(*at as usize) };
        if unsafe { VirtualProtect(at.cast(), *size as usize, protect, &mut old) } == 0 {
            return None;
        }
    }
    // Generated code ends in ExitProcess.
    let entry: extern "C" fn() -> std::convert::Infallible =
        unsafe { std::mem::transmute(base.add(image.entry() as usize)) };
    if small {
        return Some(entry());
    }
    let deep = std::thread::Builder::new().stack_size(image.stack as usize);
    deep.spawn(move || entry()).ok()?.join().ok()
}
