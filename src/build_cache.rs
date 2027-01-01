//! Windows build-only reuse. The index contains at most 32 digests. Never
//! copy, load or execute a cached artifact. Run and test always build fresh.
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptHash(
        algorithm: usize,
        key: *const u8,
        key_len: u32,
        input: *const u8,
        len: u32,
        output: *mut u8,
        output_len: u32,
    ) -> i32;
}

fn digest(bytes: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    let len = u32::try_from(bytes.len()).ok()?;
    // BCRYPT_SHA256_ALG_HANDLE, Windows 10+. CNG reads only the given
    // slice and writes exactly 32 bytes to the initialized result buffer.
    let status = unsafe {
        BCryptHash(
            0x41,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            len,
            out.as_mut_ptr(),
            32,
        )
    };
    (status == 0).then_some(out)
}

const MAX_INDEX: u64 = 1024;
const MAX_IMAGE: u64 = 16 << 20;
pub struct Index {
    path: PathBuf,
    key: [u8; 32],
    records: Vec<u8>,
}

impl Index {
    pub fn open(c: &str, cc: &std::process::Command, native: bool, kind: &str) -> Option<Self> {
        // A custom driver, sysroot or injected include may change without
        // changing the translation unit. Leave these builds uncached.
        if [
            "LARP_ZIG",
            "ZIG_LIB_DIR",
            "ZIG_LIBC",
            "C_INCLUDE_PATH",
            "CPLUS_INCLUDE_PATH",
            "CPATH",
            "LIBRARY_PATH",
            "NIX_CFLAGS_COMPILE",
            "NIX_LDFLAGS",
        ]
        .iter()
        .any(|k| env::var_os(k).is_some())
        {
            return None;
        }
        let path = env::var_os("LARP_CACHE_DIR")
            .map(PathBuf::from)
            .or_else(|| env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Larp")))?
            .join("build-v1.bin");
        if !path.is_absolute() {
            return None;
        }
        let mut key = Vec::from(digest(c.as_bytes())?);
        key.extend_from_slice(env!("CARGO_PKG_VERSION").as_bytes());
        key.extend_from_slice(kind.as_bytes());
        for p in std::iter::once(env::current_exe().ok()?)
            .chain((kind == "cc").then(|| PathBuf::from(cc.get_program())))
        {
            if !p.is_absolute() {
                return None;
            }
            let m = p.metadata().ok()?;
            key.extend_from_slice(p.as_os_str().as_encoded_bytes());
            key.extend_from_slice(&m.len().to_le_bytes());
            key.extend_from_slice(
                &m.modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_nanos()
                    .to_le_bytes(),
            );
        }
        for arg in cc.get_args() {
            key.push(0);
            key.extend_from_slice(arg.as_encoded_bytes());
        }
        if native {
            use std::arch::x86_64::__cpuid_count;
            for (leaf, subleaf) in [
                (0, 0),
                (1, 0),
                (7, 0),
                (7, 1),
                (0x80000001, 0),
                (0x80000008, 0),
            ] {
                let r = __cpuid_count(leaf, subleaf);
                // Ignore the per-processor APIC ID.
                for word in [
                    r.eax,
                    if leaf == 1 {
                        r.ebx & 0x00ff_ffff
                    } else {
                        r.ebx
                    },
                    r.ecx,
                    r.edx,
                ] {
                    key.extend_from_slice(&word.to_le_bytes());
                }
            }
            if __cpuid_count(1, 0).ecx & (1 << 27) != 0 {
                // OSXSAVE above guarantees that XGETBV is available.
                key.extend_from_slice(&unsafe { std::arch::x86_64::_xgetbv(0) }.to_le_bytes());
            }
        }
        let mut records = Vec::new();
        if let Ok(file) = fs::File::open(&path) {
            file.take(MAX_INDEX).read_to_end(&mut records).ok()?;
            records.truncate(records.len() / 32 * 32);
        }
        Some(Self {
            path,
            key: digest(&key)?,
            records,
        })
    }

    fn record(&self, bytes: &[u8]) -> Option<[u8; 32]> {
        digest(&[self.key, digest(bytes)?].concat())
    }

    pub fn hit(&self, output: &Path) -> Option<u64> {
        if self.records.is_empty() || !output.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let file = fs::File::open(output).ok()?;
        let n = file.metadata().ok()?.len();
        if !(1..=MAX_IMAGE).contains(&n) {
            return None;
        }
        let mut bytes = Vec::with_capacity(n as usize);
        file.take(n + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != n {
            return None;
        }
        let record = self.record(&bytes)?;
        self.records
            .as_chunks::<32>()
            .0
            .contains(&record)
            .then_some(n)
    }

    // An index write failure or concurrent eviction costs only a future rebuild.
    pub fn remember(&self, bytes: &[u8]) -> Option<()> {
        if bytes.len() as u64 > MAX_IMAGE {
            return None;
        }
        let record = self.record(bytes)?;
        if self.records.as_chunks::<32>().0.contains(&record) {
            return Some(());
        }
        let dir = self.path.parent()?;
        fs::create_dir_all(dir).ok()?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).ok()?;
        temp.write_all(&record).ok()?;
        temp.write_all(&self.records[..self.records.len().min(MAX_INDEX as usize - 32)])
            .ok()?;
        temp.persist(&self.path).ok()?;
        Some(())
    }
}
