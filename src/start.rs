//! The entry point of larp.exe.
#[cfg(all(windows, target_env = "msvc"))]
fn main() {
    std::process::exit(compiler::run())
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
