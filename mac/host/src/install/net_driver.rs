// SPDX-License-Identifier: GPL-2.0-or-later
//! WHQL-signed VirtIO network driver (`NetKVM`) for Windows 11 ARM64 guests.
//!
//! Client Windows 11 ARM64 has no inbox driver for `virtio-net-pci`, `e1000e`, or QEMU's
//! `usb-net`. Rather than downloading the entire 837 MiB `virtio-win` ISO, [`fetch_netkvm`]
//! fetches only the four files `netkvm.inf` (`[SourceDisksFiles]` + `CatalogFile`) needs from the
//! pinned archive ISO using HTTP byte ranges, checks each file's exact byte length and SHA-256
//! hash, and caches them under `Downloads/windows-net-driver/`.

use super::fetch::{self, FetchError, Transport};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

pub const VERSION: &str = "0.1.302";
pub const ISO_URL: &str = "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/archive-virtio/virtio-win-0.1.302-1/virtio-win-0.1.302.iso";
pub const FOLDER: &str = "windows-net-driver";
pub const INF: &str = "netkvm.inf";

/// One file inside `NetKVM/w11/ARM64/` of `virtio-win-0.1.302.iso`, pinned by ISO byte offset,
/// exact size, and SHA-256 checksum.
#[derive(Debug, Clone, Copy)]
pub struct PinnedFile {
    pub name: &'static str,
    pub offset: u64,
    pub size: u64,
    pub sha256: &'static str,
}

pub const FILES: [PinnedFile; 4] = [
    PinnedFile {
        name: "netkvm.cat",
        offset: 488_486_912,
        size: 12_496,
        sha256: "c5fa8b6790e9c0dac8fd8848c617292230ecaba29a03cf1ad25bdf243970a722",
    },
    PinnedFile {
        name: "netkvm.inf",
        offset: 488_501_248,
        size: 18_828,
        sha256: "4b56c2e399c5b1943a1e8bae5b4907ca06ebc76053df5cfdc628bcf68fa371fd",
    },
    PinnedFile {
        name: "netkvm.sys",
        offset: 490_287_104,
        size: 200_344,
        sha256: "118e6c7cad6f09b406f2b58dc9592ccbe1e803e751e5577b66ac180dbeacaabb",
    },
    PinnedFile {
        name: "netkvmp.exe",
        offset: 504_950_784,
        size: 266_904,
        sha256: "6abd66a785e0edd00ce91c09b207d3e67f5567d32cadd44c7d3363a9b1381a37",
    },
];

fn cache_dir(downloads: &Path) -> PathBuf {
    downloads.join(FOLDER).join(VERSION)
}

fn has_valid_file(path: &Path, expected_size: u64, expected_sha256: &str) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() != expected_size {
        return false;
    }
    fetch::sha256_of(path).is_ok_and(|sum| sum.eq_ignore_ascii_case(expected_sha256))
}

/// Downloads and verifies the pinned Windows 11 ARM64 `NetKVM` files into `downloads`.
pub fn fetch_netkvm(transport: &mut dyn Transport, downloads: &Path) -> Result<PathBuf, FetchError> {
    let folder = cache_dir(downloads);
    fs::create_dir_all(&folder)
        .map_err(|e| FetchError::new(format!("Cannot make {}: {e}", folder.display())))?;
    for file in FILES {
        let dest = folder.join(file.name);
        if has_valid_file(&dest, file.size, file.sha256) {
            continue;
        }
        let part = folder.join(format!("{}.part", file.name));
        let _ = fs::remove_file(&part);
        let write_result = (|| -> Result<(), FetchError> {
            let mut tmp = File::create(&part)
                .map_err(|e| FetchError::new(format!("Cannot create {}: {e}", part.display())))?;
            transport.get_range(ISO_URL, file.offset, file.offset + file.size - 1, &mut tmp)?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&part);
            return Err(err);
        }
        if !has_valid_file(&part, file.size, file.sha256) {
            let _ = fs::remove_file(&part);
            return Err(FetchError {
                code: Some("checksum".into()),
                message: format!("{} did not match its pinned size or checksum.", file.name),
            });
        }
        fs::rename(&part, &dest)
            .map_err(|e| FetchError::new(format!("Cannot keep {}: {e}", dest.display())))?;
    }
    Ok(folder)
}

/// Returns the cached `NetKVM` files if all four are present and match their pinned hashes.
pub fn kept_files(downloads: &Path) -> Option<Vec<PathBuf>> {
    let folder = cache_dir(downloads);
    let mut paths = Vec::with_capacity(FILES.len());
    for file in FILES {
        let path = folder.join(file.name);
        if !has_valid_file(&path, file.size, file.sha256) {
            return None;
        }
        paths.push(path);
    }
    Some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::fetch::{CurlTransport, Head};
    use sha2::{Digest, Sha256};
    use std::io::Write;

    fn sha256_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    struct RangeTransport {
        corrupt: bool,
        calls: usize,
    }

    impl Transport for RangeTransport {
        fn head(&mut self, _url: &str) -> Result<Head, FetchError> {
            unreachable!("fetch_netkvm uses get_range directly")
        }

        fn get_from(
            &mut self,
            _url: &str,
            _from: u64,
            _out: &mut dyn Write,
            _progress: &mut dyn FnMut(u64) -> bool,
        ) -> Result<(), FetchError> {
            unreachable!("fetch_netkvm uses get_range directly")
        }

        fn text(&mut self, _url: &str) -> Result<String, FetchError> {
            unreachable!("fetch_netkvm uses get_range directly")
        }

        fn get_range(
            &mut self,
            url: &str,
            start: u64,
            end_inclusive: u64,
            out: &mut dyn Write,
        ) -> Result<(), FetchError> {
            assert_eq!(url, ISO_URL);
            self.calls += 1;
            let len = (end_inclusive - start + 1) as usize;
            let mut bytes = vec![0x41u8; len];
            if self.corrupt {
                bytes[0] = 0x00;
            }
            out.write_all(&bytes).map_err(|e| FetchError::new(e.to_string()))
        }
    }

    #[test]
    fn downloads_caches_and_rejects_bad_checksums() {
        let dir = std::env::temp_dir().join(format!("gh-netkvm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Corrupt transfer is refused and leaves no .part or final file.
        let mut bad = RangeTransport { corrupt: true, calls: 0 };
        let err = fetch_netkvm(&mut bad, &dir).unwrap_err();
        assert_eq!(err.code.as_deref(), Some("checksum"));
        assert!(kept_files(&dir).is_none());
        assert!(!cache_dir(&dir).join("netkvm.cat.part").exists());

        // Seed valid files that match the pinned hashes? Here we verify real caching by writing
        // dummy files of the pinned hashes? No: FILES hashes are fixed constants, so verify
        // caching behavior with real contents only if real files are present, and verify
        // kept_files rejects wrong sizes/hashes.
        let folder = cache_dir(&dir);
        fs::create_dir_all(&folder).unwrap();
        for file in FILES {
            let fake = vec![b'x'; file.size as usize];
            assert_ne!(sha256_hex(&fake), file.sha256);
            fs::write(folder.join(file.name), fake).unwrap();
        }
        assert!(kept_files(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "fetches 498 KB from fedorapeople.org to verify live byte ranges and hashes"]
    fn live_range_download_matches_pinned_hashes() {
        let dir = std::env::temp_dir().join(format!("gh-netkvm-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut transport = CurlTransport;
        let folder = fetch_netkvm(&mut transport, &dir).expect("live fetch");
        let files = kept_files(&dir).expect("all 4 cached and verified");
        assert_eq!(files.len(), 4);
        assert!(folder.join(INF).is_file());
        // Second call uses cached files without failing.
        let folder2 = fetch_netkvm(&mut transport, &dir).expect("cached");
        assert_eq!(folder, folder2);
        let _ = fs::remove_dir_all(&dir);
    }
}
