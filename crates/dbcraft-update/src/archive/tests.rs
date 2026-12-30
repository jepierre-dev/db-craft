use std::fs;

use super::*;

#[path = "../../tests/common/packages.rs"]
mod packages;

pub use packages::TempDir;
use packages::{file, package, Entry, Kind};

const ROOT: &str = "dbcraft-v1/";

fn try_out(is_zip: bool, bytes: &[u8]) -> (Result<(), UpdateError>, TempDir) {
    let dir = TempDir::new();
    let (path, into) = (dir.0.join("package"), dir.0.join("new"));
    fs::write(&path, bytes).unwrap();
    fs::create_dir(&into).unwrap();
    let names = ["dbcraft".to_string(), "dbcraft-mcp".to_string()];
    let wanted = Wanted {
        root: ROOT.to_string(),
        names: &names,
        into: &into,
        go_on: &|| Ok(()),
    };
    (extract(File::open(path).unwrap(), is_zip, &wanted), dir)
}

fn good() -> Vec<Entry> {
    vec![
        Entry {
            path: ROOT.to_string(),
            kind: Kind::Folder,
            content: Vec::new(),
        },
        file("dbcraft-v1/README.md", b"text"),
        file("dbcraft-v1/dbcraft", &[7; 200_000]),
        file("dbcraft-v1/licenses/dbcraft", b"not this one"),
        file("dbcraft-v1/dbcraft-mcp", &[8; 512]),
        file("dbcraft", b"nor this one"),
    ]
}

#[test]
fn takes_out_the_programs_and_nothing_else() {
    for is_zip in [true, false] {
        let (result, dir) = try_out(is_zip, &package(is_zip, &good()));
        result.unwrap();
        let new = dir.0.join("new");
        assert_eq!(fs::read(new.join("dbcraft")).unwrap(), [7; 200_000]);
        assert_eq!(fs::read(new.join("dbcraft-mcp")).unwrap(), [8; 512]);
        assert_eq!(fs::read_dir(new).unwrap().count(), 2);
    }
}

#[test]
fn a_path_that_leaves_its_folder_rejects_the_package() {
    let paths = [
        "../dbcraft",
        "dbcraft-v1/../../evil",
        "/etc/evil",
        "C:/evil",
        "..\\evil",
        "dbcraft-v1//dbcraft",
        "dbcraft-v1/./dbcraft",
    ];
    for is_zip in [true, false] {
        for path in paths {
            let mut entries = good();
            entries.insert(0, file(path, b"evil"));
            let (result, dir) = try_out(is_zip, &package(is_zip, &entries));
            assert!(matches!(result, Err(UpdateError::BadPackage(_))), "{path}");
            assert_eq!(fs::read_dir(dir.0.join("new")).unwrap().count(), 0);
            assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
        }
    }
}

#[test]
fn links_repeated_missing_and_empty_programs_are_rejected() {
    let link = Entry {
        path: "dbcraft-v1/other".to_string(),
        kind: Kind::Link,
        content: Vec::new(),
    };
    let mut linked = good();
    linked.push(link);
    let mut repeated = good();
    repeated.push(file("dbcraft-v1/dbcraft", b"another"));
    let mut missing = good();
    missing.remove(4);
    let mut empty = good();
    empty[2].content.clear();
    for entries in [linked, repeated, missing, empty] {
        for is_zip in [true, false] {
            let (result, _dir) = try_out(is_zip, &package(is_zip, &entries));
            assert!(matches!(result, Err(UpdateError::BadPackage(_))));
        }
    }
}

#[test]
fn no_damage_makes_it_panic_or_accept_half_a_program() {
    for is_zip in [true, false] {
        let mut entries = good();
        // Small, to be able to cut it everywhere.
        entries[2].content = (0..700_u32).map(|i| (i * i % 251) as u8).collect();
        let whole = package(is_zip, &entries);
        for end in (0..whole.len()).step_by(23) {
            let (result, _dir) = try_out(is_zip, &whole[..end]);
            assert!(result.is_err(), "cut at {end}");
        }
        for at in (0..whole.len()).step_by(11) {
            let mut damaged = whole.clone();
            damaged[at] ^= 0xff;
            let (result, dir) = try_out(is_zip, &damaged);
            // It may have been in something that is not used, like a date or the readme.
            if result.is_ok() {
                for entry in [&entries[2], &entries[4]] {
                    let name = entry.path.strip_prefix(ROOT).unwrap();
                    let program = fs::read(dir.0.join("new").join(name)).unwrap();
                    assert!(program == entry.content, "{name}, damaged at {at}");
                }
            }
        }
    }
}

/// With the packages of a real release: `DBCRAFT_TEST_PACKAGES` is the folder where they are.
#[test]
#[ignore = "needs downloaded packages"]
fn opens_the_published_packages() {
    let folder = std::env::var_os("DBCRAFT_TEST_PACKAGES").expect("DBCRAFT_TEST_PACKAGES");
    let mut opened = 0;
    for path in fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (root, names) = if name.ends_with(".zip") {
            (String::new(), ["dbcraft.exe", "dbcraft-mcp.exe"])
        } else if let Some(stem) = name.strip_suffix(".tar.gz") {
            (format!("{stem}/"), ["dbcraft", "dbcraft-mcp"])
        } else {
            continue;
        };
        let dir = TempDir::new();
        let names = names.map(str::to_string);
        let wanted = Wanted {
            root,
            names: &names,
            into: &dir.0,
            go_on: &|| Ok(()),
        };
        extract(File::open(&path).unwrap(), name.ends_with(".zip"), &wanted).unwrap();
        for program in &names {
            let bytes = fs::read(dir.0.join(program)).unwrap();
            println!("{name}: {program} {} {:02x?}", bytes.len(), &bytes[..4]);
        }
        opened += 1;
    }
    assert!(opened > 0);
}
