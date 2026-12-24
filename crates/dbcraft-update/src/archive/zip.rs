use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};

use flate2::read::DeflateDecoder;
use flate2::CrcReader;

use super::{bad, is_safe, Wanted};
use crate::error::UpdateError;

const END: &[u8; 4] = b"PK\x05\x06";
const END_SIZE: usize = 22;
const ENTRY: &[u8; 4] = b"PK\x01\x02";
const ENTRY_SIZE: usize = 46;
const LOCAL: &[u8; 4] = b"PK\x03\x04";
const LOCAL_SIZE: usize = 30;
const MAX_DIRECTORY: u32 = 1024 * 1024;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;
const ENCRYPTED: u16 = 1;

pub(super) fn extract(mut file: File, wanted: &Wanted) -> Result<(), UpdateError> {
    let directory = read_directory(&mut file)?;
    let mut rest = directory.as_slice();
    let mut entries = Vec::new();
    // All of them before writing anything.
    while !rest.is_empty() {
        let (entry, after) = Entry::parse(rest).ok_or(bad("una entrada está dañada"))?;
        rest = after;
        if !is_safe(&entry.path) {
            return Err(bad("una ruta sale de su carpeta"));
        }
        if entry.is_link {
            return Err(bad("contiene enlaces u otra cosa que no es un archivo"));
        }
        entries.push(entry);
    }
    for entry in &entries {
        if let Some(name) = wanted.name_of(&entry.path) {
            entry.write(&mut file, name, wanted)?;
        }
    }
    Ok(())
}

fn read_directory(file: &mut File) -> Result<Vec<u8>, UpdateError> {
    let length = file.metadata()?.len();
    if length < END_SIZE as u64 {
        return Err(bad("no es un zip"));
    }
    let tail = length.min((END_SIZE + usize::from(u16::MAX)) as u64);
    let mut end = vec![0; tail as usize];
    file.seek(SeekFrom::Start(length - tail))?;
    read(file, &mut end)?;
    // The last one, because it can have a comment after it.
    let mut at = (0..=end.len() - END_SIZE).rev();
    let at = at.find(|at| end[*at..].starts_with(END));
    let end = &end[at.ok_or(bad("no es un zip"))?..];
    let (size, start) = (number(end, 12), number(end, 16));
    if size > MAX_DIRECTORY || u64::from(start) + u64::from(size) > length {
        return Err(bad("su índice está dañado"));
    }
    let mut directory = vec![0; size as usize];
    file.seek(SeekFrom::Start(start.into()))?;
    read(file, &mut directory)?;
    Ok(directory)
}

struct Entry {
    path: String,
    is_link: bool,
    flags: u16,
    method: u16,
    sum: u32,
    packed: u32,
    size: u32,
    at: u32,
}

impl Entry {
    fn parse(bytes: &[u8]) -> Option<(Self, &[u8])> {
        if bytes.len() < ENTRY_SIZE || !bytes.starts_with(ENTRY) {
            return None;
        }
        let name = usize::from(short(bytes, 28));
        let extra = usize::from(short(bytes, 30)) + usize::from(short(bytes, 32));
        let (own, after) = bytes.split_at_checked(ENTRY_SIZE + name + extra)?;
        let path = own[ENTRY_SIZE..ENTRY_SIZE + name].to_vec();
        let entry = Self {
            path: String::from_utf8(path).ok()?,
            // The upper half is the mode in Unix.
            is_link: (number(own, 38) >> 16) & 0o170_000 == 0o120_000,
            flags: short(own, 8),
            method: short(own, 10),
            sum: number(own, 16),
            packed: number(own, 20),
            size: number(own, 24),
            at: number(own, 42),
        };
        Some((entry, after))
    }

    fn write(&self, file: &mut File, name: &str, wanted: &Wanted) -> Result<(), UpdateError> {
        // The names here can have other lengths than in the index.
        let mut local = [0; LOCAL_SIZE];
        file.seek(SeekFrom::Start(self.at.into()))?;
        read(file, &mut local)?;
        if !local.starts_with(LOCAL) || self.flags & ENCRYPTED != 0 {
            return Err(bad("una entrada está dañada"));
        }
        let skip = i64::from(short(&local, 26)) + i64::from(short(&local, 28));
        file.seek(SeekFrom::Current(skip))?;
        let packed = BufReader::new(file).take(self.packed.into());
        match self.method {
            STORED => self.write_from(packed, name, wanted),
            DEFLATED => self.write_from(DeflateDecoder::new(packed), name, wanted),
            _ => Err(bad("usa una compresión desconocida")),
        }
    }

    fn write_from(&self, from: impl Read, name: &str, wanted: &Wanted) -> Result<(), UpdateError> {
        let mut from = CrcReader::new(from);
        wanted.write(name, &mut from, self.size.into())?;
        let is_whole = from.crc().sum() == self.sum;
        is_whole.then_some(()).ok_or(bad("está dañado"))
    }
}

fn read(file: &mut File, into: &mut [u8]) -> Result<(), UpdateError> {
    file.read_exact(into).map_err(|_| bad("está cortado"))
}

fn short(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
