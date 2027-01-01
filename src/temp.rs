//! Files and folders with a short life beside the output.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
};

/// Removed when dropped, unless it has moved to its final place.
pub struct Temp(PathBuf);

/// Names carry the process id. It tells a later build whether the owner is gone.
fn create(dir: &Path, make: impl Fn(&Path) -> io::Result<()>) -> io::Result<Temp> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".larp-{}-{n}", process::id()));
        match make(&path) {
            // Left behind by a dead process with the same id.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 10_000 => {}
            made => return made.map(|()| Temp(path)),
        }
    }
}

impl Temp {
    pub fn file(dir: &Path, bytes: &[u8]) -> io::Result<Self> {
        create(dir, |p| fs::File::create_new(p).map(drop)).and_then(|t| {
            fs::write(&t.0, bytes)?;
            Ok(t)
        })
    }

    pub fn folder(dir: &Path) -> io::Result<Self> {
        create(dir, |p| {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut b = fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b.create(p)
        })
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Replace `dest` in one step, so that it is never partly written.
    pub fn persist(self, dest: &Path) -> io::Result<()> {
        // A virus scanner or the last run can hold the old file for a moment.
        let mut wait = 1;
        loop {
            match fs::rename(&self.0, dest) {
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && wait < 200 => {
                    std::thread::sleep(std::time::Duration::from_millis(wait));
                    wait *= 2;
                }
                Ok(()) => {
                    // The old name is gone, so there is nothing to remove.
                    std::mem::forget(self);
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0).or_else(|_| fs::remove_dir_all(&self.0));
    }
}

/// Remove what an interrupted build left in a folder.
pub fn sweep(dir: &Path) {
    let Ok(items) = fs::read_dir(dir) else { return };
    for item in items.flatten() {
        let name = item.file_name();
        let owner = name
            .to_str()
            .and_then(|s| s.strip_prefix(".larp-")?.split_once('-')?.0.parse().ok());
        if owner.is_some_and(|pid| !alive(pid)) {
            drop(Temp(item.path()));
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
