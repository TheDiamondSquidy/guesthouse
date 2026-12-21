//! Looking Glass: an IVSHMEM device whose memory is a file on the host, which the Looking Glass host
//! program in Windows writes frames into and its client on the host reads. The app makes the file
//! before QEMU starts, so the jail can let QEMU open that one file and nothing else in its folder.

use crate::failure::{Failure, Result};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The setting's name, for `guesthouse-vm set NAME looking-glass SIZE`.
pub const SETTING: &str = "looking-glass";
/// The file's name in the shared memory folder, which the Looking Glass client opens by default.
pub const FILE_NAME: &str = "looking-glass";
/// QEMU's ID for the memory, and the device's.
const MEMORY_ID: &str = "looking-glass";
/// IVSHMEM wants a power of two, and Looking Glass at least what its frames need.
pub const SMALLEST_MIB: u32 = 32;
pub const LARGEST_MIB: u32 = 1024;
/// Read and written by the user's own processes only: QEMU and the Looking Glass client.
const MODE: u32 = 0o600;

/// The shared memory a machine gets for Looking Glass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookingGlass {
    pub path: PathBuf,
    pub mib: u32,
}

impl LookingGlass {
    /// For a machine whose setting is `mib`, in the shared memory folder, or nothing when it's off.
    pub fn for_setting(shared_memory: &Path, mib: u32) -> Option<Self> {
        (mib != 0).then(|| Self { path: shared_memory.join(FILE_NAME), mib })
    }

    /// QEMU's words for it.
    pub fn arguments(&self) -> Vec<String> {
        vec![
            "-object".to_owned(),
            format!(
                "memory-backend-file,id={MEMORY_ID},mem-path={},size={}M,share=on",
                self.path.display(),
                self.mib
            ),
            "-device".to_owned(),
            format!("ivshmem-plain,memdev={MEMORY_ID}"),
        ]
    }

    /// Makes the file at its size, or sizes the one a run before left, before QEMU opens it.
    pub fn prepare(&self) -> Result<()> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(MODE)
            .open(&self.path)
            .map_err(|error| Failure(format!("Could not make {}: {error}", self.path.display())))?;
        file.set_len(u64::from(self.mib) << 20)
            .map_err(|error| Failure(format!("Could not size {}: {error}", self.path.display())))?;
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(MODE));
        Ok(())
    }
}

/// Whether `mib` is a size the setting takes: off, or a power of two Looking Glass can use.
pub fn valid_size(mib: u32) -> bool {
    mib == 0 || ((SMALLEST_MIB..=LARGEST_MIB).contains(&mib) && mib.is_power_of_two())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_gives_nothing() {
        assert_eq!(LookingGlass::for_setting(Path::new("/dev/shm"), 0), None);
    }

    #[test]
    fn the_device_shares_a_file_of_its_size() {
        let glass = LookingGlass::for_setting(Path::new("/dev/shm"), 64).unwrap();
        assert_eq!(glass.path, Path::new("/dev/shm/looking-glass"));
        let words = glass.arguments();
        assert_eq!(words[0], "-object");
        assert!(words[1].contains("mem-path=/dev/shm/looking-glass,size=64M,share=on"), "{}", words[1]);
        assert_eq!(words[3], "ivshmem-plain,memdev=looking-glass");
    }

    #[test]
    fn sizes_are_powers_of_two_in_range() {
        assert!(valid_size(0) && valid_size(32) && valid_size(64) && valid_size(128) && valid_size(1024));
        assert!(!valid_size(16) && !valid_size(48) && !valid_size(2048));
    }

    #[test]
    fn prepare_makes_the_file_at_its_size() {
        let folder = std::env::temp_dir().join(format!("gh-lg-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let glass = LookingGlass::for_setting(&folder, 32).unwrap();
        glass.prepare().unwrap();
        let found = fs::metadata(&glass.path).unwrap();
        assert_eq!(found.len(), 32 << 20);
        assert_eq!(found.permissions().mode() & 0o777, MODE);
        fs::remove_dir_all(&folder).unwrap();
    }
}
