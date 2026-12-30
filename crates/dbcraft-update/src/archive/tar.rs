use std::fs::File;
use std::io::{BufReader, Read};

use flate2::read::GzDecoder;

use super::{bad, is_safe, Wanted};
use crate::error::UpdateError;

const BLOCK: usize = 512;
/// Of the whole package without compression, so that a small one cannot keep us busy for ever.
const MAX_TOTAL: u64 = 1024 * 1024 * 1024;

pub(super) fn extract(file: File, wanted: &Wanted) -> Result<(), UpdateError> {
    let mut tar = GzDecoder::new(BufReader::new(file)).take(MAX_TOTAL);
    loop {
        let mut header = [0; BLOCK];
        tar.read_exact(&mut header)
            .map_err(|_| bad("está cortado"))?;
        // Two empty blocks end it. The sum of the whole comes after them, and is checked on the way.
        if header.iter().all(|b| *b == 0) {
            let end = std::io::copy(&mut tar, &mut std::io::sink());
            return end.map(drop).map_err(|_| bad("está dañado"));
        }
        let entry = Entry::parse(&header).ok_or(bad("una entrada está dañada"))?;
        let mut content = (&mut tar).take(entry.size);
        match entry.kind {
            b'0' | 0 => {
                if !is_safe(&entry.path) {
                    return Err(bad("una ruta sale de su carpeta"));
                }
                if let Some(name) = wanted.name_of(&entry.path) {
                    wanted.write(name, &mut content, entry.size)?;
                }
            }
            b'5' if is_safe(&entry.path) => {}
            b'5' => return Err(bad("una ruta sale de su carpeta")),
            // Extra details of the next entry, or of all, that some versions of tar add.
            b'x' | b'g' => {}
            _ => return Err(bad("contiene enlaces u otra cosa que no es un archivo")),
        }
        let padding = entry.size.next_multiple_of(BLOCK as u64) - entry.size;
        let rest = content.limit() + padding;
        let skipped = std::io::copy(&mut (&mut tar).take(rest), &mut std::io::sink());
        if skipped.ok() != Some(rest) {
            return Err(bad("está cortado"));
        }
    }
}

struct Entry {
    path: String,
    size: u64,
    kind: u8,
}

impl Entry {
    fn parse(header: &[u8; BLOCK]) -> Option<Self> {
        let sum: u64 = header
            .iter()
            .enumerate()
            // The sum counts its own field as spaces.
            .map(|(i, b)| u64::from(if (148..156).contains(&i) { b' ' } else { *b }))
            .sum();
        if octal(&header[148..156])? != sum {
            return None;
        }
        let mut path = text(&header[..100])?;
        // GNU tar writes another mark and uses these bytes for something else.
        let prefix = text(&header[345..500])?;
        if &header[257..263] == b"ustar\0" && !prefix.is_empty() {
            path = format!("{prefix}/{path}");
        }
        Some(Self {
            path,
            size: octal(&header[124..136])?,
            kind: header[156],
        })
    }
}

fn text(field: &[u8]) -> Option<String> {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8(field[..end].to_vec()).ok()
}

fn octal(field: &[u8]) -> Option<u64> {
    let digits = std::str::from_utf8(field).ok()?;
    let digits = digits.trim_matches([' ', '\0']);
    let valid = !digits.is_empty() && digits.bytes().all(|c| matches!(c, b'0'..=b'7'));
    valid.then(|| u64::from_str_radix(digits, 8).ok()).flatten()
}
