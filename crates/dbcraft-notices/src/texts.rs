//! The licence texts, each one only once however many crates bring it.

use std::collections::HashMap;
use std::io;
use std::path::Path;

/// Folders of a crate that do not end in a program: its tests, the pictures of its manual, and a copy
/// of D-Bus that is only compiled with an option that we do not use.
const LEFT_OUT: [&str; 6] = ["tests", "examples", "benches", "assets", "cmake", "vendor"];
const CODE: [&str; 8] = ["rs", "go", "py", "pl", "h", "c", "html", "toml"];

#[derive(Default)]
pub struct Texts {
    all: Vec<String>,
    /// By their words: two copies often differ only in how the lines are cut.
    known: HashMap<String, usize>,
}

impl Texts {
    /// Returns its number, from 1.
    pub fn add(&mut self, text: &str) -> usize {
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        *self.known.entry(words).or_insert_with(|| {
            let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
            self.all.push(text.trim_matches('\n').to_string());
            self.all.len()
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &str)> {
        (1..).zip(self.all.iter().map(String::as_str))
    }
}

/// The licences and notices that a crate brings, in order.
pub fn of_folder(folder: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    look_in(folder, &mut found)?;
    Ok(found)
}

fn look_in(folder: &Path, found: &mut Vec<String>) -> io::Result<()> {
    let mut entries = std::fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if entry.file_type()?.is_dir() {
            if !LEFT_OUT.contains(&name.as_str()) {
                look_in(&path, found)?;
            }
        } else if is_notice(&path, &name) {
            // Some old ones are not in UTF-8.
            found.push(String::from_utf8_lossy(&std::fs::read(&path)?).into_owned());
        }
    }
    Ok(())
}

fn is_notice(path: &Path, name: &str) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    if CODE.contains(&extension.to_lowercase().as_str()) {
        return false;
    }
    let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
    let folder = folder.to_string_lossy().to_lowercase();
    // The fonts of egui explain their licences in a file with the name of each font.
    let is_about_a_font = folder == "fonts" && extension == "txt";
    let words = ["license", "licence", "copying", "notice", "copyright"];
    folder == "licenses" || is_about_a_font || words.iter().any(|word| name.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_kept_once() {
        let mut texts = Texts::default();
        assert_eq!(texts.add("\nMIT  License\r\nfree\n"), 1);
        assert_eq!(texts.add("MIT License free"), 1);
        assert_eq!(texts.add("ISC"), 2);
        let all: Vec<_> = texts.iter().collect();
        assert_eq!(all, [(1, "MIT  License\nfree"), (2, "ISC")]);
    }

    #[test]
    fn knows_a_notice_by_its_name() {
        for (path, expected) in [
            ("x/LICENSE-MIT", true),
            ("x/COPYING.LIB", true),
            ("x/LICENSES/CC0-1.0.txt", true),
            ("x/fonts/UFL.txt", true),
            ("x/README.md", false),
            ("x/src/license.rs", false),
        ] {
            let path = Path::new(path);
            let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
            assert_eq!(is_notice(path, &name), expected, "{path:?}");
        }
    }
}
