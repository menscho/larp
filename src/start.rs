//! The entry point of larp.exe.
#![cfg_attr(all(windows, target_env = "msvc"), no_main)]

/// The process starts here, without the start code of the C library: std needs
/// none of it. The linker reserves an 8 MiB stack for deep syntax.
#[cfg(all(windows, target_env = "msvc"))]
#[unsafe(no_mangle)]
extern "system" fn start() -> ! {
    std::process::exit(compiler::run())
}

/// What the prebuilt std asks of the C++ library. The real parts would bring
/// 40 KB of C start code along, and a process that never unwinds needs none.
#[cfg(all(windows, target_env = "msvc"))]
mod crt {
    /// Panics abort, so this only tells the system to look for the next handler.
    #[unsafe(no_mangle)]
    extern "C" fn __CxxFrameHandler3() -> i32 {
        1
    }
    /// `process::exit` flushes the output. Nothing else waits for the end.
    #[unsafe(no_mangle)]
    extern "C" fn atexit(_: extern "C" fn()) -> i32 {
        0
    }
    #[unsafe(export_name = "\x01??_7type_info@@6B@")]
    static TYPE_INFO: usize = 0;
}

// Elsewhere create an equivalent thread instead of relying on host defaults.
#[cfg(not(all(windows, target_env = "msvc")))]
fn main() {
    let status = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(compiler::run)
        .expect("compiler thread")
        .join()
        .expect("compiler thread");
    std::process::exit(status);
}
