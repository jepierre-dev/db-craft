//! What Windows shows about a program: its name, version and icon.
//!
//! Shared by the build scripts of the two programs. It writes the resources in the format of a `.res`
//! file, so that no other crate is needed: the linker of Visual Studio takes it as it is, and for the
//! GNU one `windres` turns it into an object. `.github/scripts/check-metadata.ps1` reads the result.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const PRODUCT: &str = "DB Craft";
/// As in LICENSE-MIT.
const COMPANY: &str = "DB Craft Contributors";
const COPYRIGHT: &str = "Copyright (c) 2026 DB Craft Contributors. MIT OR Apache-2.0";

// Types of resource.
const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;
const VERSION: u16 = 16;

const US_ENGLISH: u16 = 0x0409;
const UNICODE: u16 = 1200;

/// Adds the resources to the program of this package, if it is built for Windows.
pub fn add(program: &str, description: &str) {
    let icon = Path::new(&variable("CARGO_MANIFEST_DIR")).join("../../assets/branding/logo.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if variable("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }

    let icon = fs::read(&icon).expect("the icon of the program");
    let mut resources = resource(0, 0, 0, &[]); // How every file of this format starts.
    add_icon(&mut resources, &icon);
    let version = version(program, description, &variable("CARGO_PKG_VERSION"));
    resources.extend(resource(VERSION, 1, US_ENGLISH, &version));

    let file = Path::new(&variable("OUT_DIR")).join("windows.res");
    fs::write(&file, resources).expect("the resources can be written");
    let file = if variable("CARGO_CFG_TARGET_ENV") == "gnu" {
        match object(&file) {
            Some(object) => object,
            None => {
                println!("cargo:warning={program} has no icon or version: windres did not run");
                return;
            }
        }
    } else {
        file
    };
    println!("cargo:rustc-link-arg-bins={}", file.display());
}

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"))
}

/// The same resources in the only format that the GNU linker knows.
fn object(file: &Path) -> Option<PathBuf> {
    let object = file.with_extension("o");
    let done = Command::new("windres")
        .args(["-J", "res", "-O", "coff", "-i"])
        .arg(file)
        .arg("-o")
        .arg(&object)
        .status();
    done.is_ok_and(|status| status.success()).then_some(object)
}

/// A resource of a `.res` file: RESOURCEHEADER and its data.
fn resource(kind: u16, id: u16, language: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(32u32.to_le_bytes()); // Length of this header.
                                       // The type and the name are numbers, and the memory flags are not used any more.
    push_words(&mut bytes, &[0xFFFF, kind, 0xFFFF, id, 0, 0, 0, language]);
    bytes.extend([0; 8]); // Two versions that nobody reads.
    bytes.extend(data);
    align(&mut bytes);
    bytes
}

/// Takes an `.ico` apart: Windows wants each size on its own, and an index of them.
fn add_icon(resources: &mut Vec<u8>, icon: &[u8]) {
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    let mut index = icon[..6].to_vec();
    for (id, entry) in (1..=count).zip(icon[6..].as_chunks::<16>().0) {
        let number = |at| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let (length, start) = (number(8), number(12));
        resources.extend(resource(ICON, id, US_ENGLISH, &icon[start..start + length]));
        // The same entry, with the number of the resource instead of the position in the file.
        index.extend(&entry[..12]);
        index.extend(id.to_le_bytes());
    }
    // Explorer takes the first group.
    resources.extend(resource(ICON_GROUP, 1, US_ENGLISH, &index));
}

/// VS_VERSIONINFO.
fn version(program: &str, description: &str, version: &str) -> Vec<u8> {
    let (numbers, prerelease) = match version.split_once('-') {
        Some((numbers, _)) => (numbers, true),
        None => (version, false),
    };
    let numbers: Vec<u32> = numbers
        .split('.')
        .map(|part| part.parse().unwrap())
        .collect();
    let [major, minor, patch] = numbers[..] else {
        panic!("{version} is not a version");
    };

    let mut fixed = Vec::new();
    for number in [
        0xFEEF_04BD, // Signature.
        0x0001_0000, // Version of the structure.
        major << 16 | minor,
        patch << 16,
        major << 16 | minor,
        patch << 16,
        0x3F,                             // Which flags are valid.
        if prerelease { 0x2 } else { 0 }, // VS_FF_PRERELEASE.
        0x0004_0004,                      // Windows NT, 32 bits or more.
        1,                                // An application.
        0,
        0,
        0,
    ] {
        fixed.extend(u32::to_le_bytes(number));
    }

    let texts = [
        ("CompanyName", COMPANY),
        ("FileDescription", description),
        ("FileVersion", version),
        ("InternalName", program),
        ("LegalCopyright", COPYRIGHT),
        ("OriginalFilename", &format!("{program}.exe")),
        ("ProductName", PRODUCT),
        ("ProductVersion", version),
    ]
    .map(|(name, text)| {
        let text = utf16(text);
        block(name, true, text.len() / 2, &text, &[])
    });
    let table = format!("{US_ENGLISH:04x}{UNICODE:04x}");
    let texts = block(
        "StringFileInfo",
        true,
        0,
        &[],
        &[block(&table, true, 0, &[], &texts)],
    );

    let mut language = Vec::new();
    push_words(&mut language, &[US_ENGLISH, UNICODE]);
    let language = block("Translation", false, language.len(), &language, &[]);
    let language = block("VarFileInfo", true, 0, &[], &[language]);

    block(
        "VS_VERSION_INFO",
        false,
        fixed.len(),
        &fixed,
        &[texts, language],
    )
}

/// The piece that version information is made of. `length` is in words for a text and in bytes for
/// anything else.
fn block(name: &str, text: bool, length: usize, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    push_words(&mut bytes, &[0, length as u16, u16::from(text)]);
    bytes.extend(utf16(name));
    align(&mut bytes);
    bytes.extend(value);
    for child in children {
        align(&mut bytes);
        bytes.extend(child);
    }
    let whole = (bytes.len() as u16).to_le_bytes();
    bytes[..2].copy_from_slice(&whole);
    bytes
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn push_words(bytes: &mut Vec<u8>, words: &[u16]) {
    bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn align(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}
