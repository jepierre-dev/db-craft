//! Packages for the tests, also those that nobody should make.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::{Compression, Crc};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("dbcraft-update-{}-{number}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        // On macOS and Linux the temporary folder can be a link.
        Self(if cfg!(windows) {
            dir
        } else {
            dir.canonicalize().unwrap()
        })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A program that has just ended may still have its file taken.
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
}

pub struct Entry {
    pub path: String,
    pub kind: Kind,
    pub content: Vec<u8>,
}

pub fn file(path: &str, content: &[u8]) -> Entry {
    Entry {
        path: path.to_string(),
        kind: Kind::File,
        content: content.to_vec(),
    }
}

pub fn package(is_zip: bool, entries: &[Entry]) -> Vec<u8> {
    if is_zip {
        zip(entries)
    } else {
        tar_gz(entries)
    }
}

fn tar_gz(entries: &[Entry]) -> Vec<u8> {
    let mut tar = GzEncoder::new(Vec::new(), Compression::fast());
    for entry in entries {
        let mut header = [0_u8; 512];
        let kind = match entry.kind {
            Kind::File => b'0',
            Kind::Folder => b'5',
            Kind::Link => b'2',
        };
        header[..entry.path.len()].copy_from_slice(entry.path.as_bytes());
        header[100..107].copy_from_slice(b"0000755");
        let size = format!("{:011o}", entry.content.len());
        header[124..135].copy_from_slice(size.as_bytes());
        header[148..156].copy_from_slice(b"        ");
        header[156] = kind;
        header[257..265].copy_from_slice(b"ustar\x0000");
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        tar.write_all(&header).unwrap();
        tar.write_all(&entry.content).unwrap();
        let padding = entry.content.len().next_multiple_of(512) - entry.content.len();
        tar.write_all(&vec![0; padding]).unwrap();
    }
    tar.write_all(&[0; 1024]).unwrap();
    tar.finish().unwrap()
}

fn zip(entries: &[Entry]) -> Vec<u8> {
    let (mut zip, mut index) = (Vec::new(), Vec::new());
    for entry in entries {
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(&entry.content).unwrap();
        let packed = packed.finish().unwrap();
        let (at, length) = (zip.len() as u32, entry.content.len() as u32);
        // Version, flags, method and date, which nobody looks at here.
        let mut common = vec![20, 0, 0, 0, 8, 0, 0, 0, 0, 0];
        let mut sum = Crc::new();
        sum.update(&entry.content);
        common.extend(sum.sum().to_le_bytes());
        common.extend((packed.len() as u32).to_le_bytes());
        common.extend(length.to_le_bytes());
        common.extend((entry.path.len() as u16).to_le_bytes());
        common.extend([0, 0]);
        zip.extend(b"PK\x03\x04");
        zip.extend(&common);
        zip.extend(entry.path.as_bytes());
        zip.extend(packed);
        index.extend(b"PK\x01\x02\x14\x00");
        index.extend(&common);
        index.extend([0; 6]);
        let mode: u32 = if entry.kind == Kind::Link {
            0o120_777
        } else {
            0
        };
        index.extend((mode << 16).to_le_bytes());
        index.extend(at.to_le_bytes());
        index.extend(entry.path.as_bytes());
    }
    let (at, count) = (zip.len() as u32, (entries.len() as u16).to_le_bytes());
    let size = index.len() as u32;
    zip.extend(index);
    zip.extend(b"PK\x05\x06\0\0\0\0");
    zip.extend([count, count].concat());
    zip.extend(size.to_le_bytes());
    zip.extend(at.to_le_bytes());
    zip.extend([0, 0]);
    zip
}
