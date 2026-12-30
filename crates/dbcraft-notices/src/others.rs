//! What is inside the programs and is not a crate, or is hidden in one that does not say it.

use std::error::Error;
use std::fmt::Write;

use crate::packages::Package;
use crate::texts::Texts;

const FONTS: [(&str, &str); 2] = [
    (
        "Inter",
        include_str!("../../dbcraft-ui/assets/fonts/Inter-OFL.txt"),
    ),
    (
        "JetBrains Mono",
        include_str!("../../dbcraft-ui/assets/fonts/JetBrainsMono-OFL.txt"),
    ),
];

/// Of the fonts of egui, the ones that it compiles without `monochrome_emoji_fonts`, as we do.
const FONTS_OF_EGUI: &str = "\
Ubuntu Light, Hack and egui-icons, which is a part of emoji-icon-font | see epaint_default_fonts above
    that crate also brings the text of Noto Emoji, a font that is not in these programs";

/// `release.yml` links it statically, and only on Windows.
const MICROSOFT: &str = "
== The C runtime of Microsoft ==

The Windows programs are built with Visual C++ and have inside its C runtime and the Universal C \
Runtime,
copyright Microsoft Corporation. They are not free software: they are here only as a part of these \
programs,
under the licence terms of Visual Studio and of the Windows SDK, and the licence of DB Craft does \
not cover them.
https://visualstudio.microsoft.com/license-terms/
https://learn.microsoft.com/legal/windows-sdk/redist
";

pub fn write(
    out: &mut String,
    texts: &mut Texts,
    system: &str,
    packages: &[Package],
) -> Result<(), Box<dyn Error>> {
    writeln!(out, "\n== Fonts ==\n")?;
    for (name, licence) in FONTS {
        writeln!(out, "{name} | OFL-1.1 | {}", texts.add(licence))?;
    }
    writeln!(out, "{FONTS_OF_EGUI}")?;

    let (version, blessing) = sqlite(packages)?;
    writeln!(out, "\n== SQLite ==\n")?;
    writeln!(out, "SQLite {version} | public domain")?;
    writeln!(
        out,
        "    it comes in libsqlite3-sys, whose licence is only for the crate. Its sources say:\n"
    )?;
    writeln!(out, "{blessing}")?;

    if system.starts_with("windows") {
        out.push_str(MICROSOFT);
    }
    Ok(())
}

/// Its version, and what its authors say in the place of a licence.
fn sqlite(packages: &[Package]) -> Result<(String, String), Box<dyn Error>> {
    let package = packages.iter().find(|one| one.name == "libsqlite3-sys");
    let package = package.ok_or("where does SQLite come from? libsqlite3-sys is not there")?;
    let header = std::fs::read_to_string(package.folder.join("sqlite3/sqlite3.h"))?;
    Ok(about_sqlite(&header).ok_or("sqlite3.h has another format")?)
}

fn about_sqlite(header: &str) -> Option<(String, String)> {
    let (_, version) = header.split_once("#define SQLITE_VERSION ")?;
    let version = version.split('"').nth(1)?.to_string();
    let (comment, _) = header.split_once("****")?;
    let lines = comment.lines().map(|line| line.trim_start_matches('*'));
    let lines = lines.skip_while(|line| !line.contains("disclaims copyright"));
    let lines: Vec<_> = lines.map(str::trim_end).collect();
    let blessing = lines.join("\n").trim_end().to_string();
    (!blessing.is_empty()).then_some((version, blessing))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_sqlite_says() {
        let header = "/*\n** 2001-09-15\n**\n** The author disclaims copyright to this.\n**\n\
                      **    May you do good\n**\n*****\n** This file\n*/\n\
                      #define SQLITE_VERSION        \"3.1.2\"\n";
        let (version, blessing) = about_sqlite(header).unwrap();
        assert_eq!(version, "3.1.2");
        assert_eq!(
            blessing,
            " The author disclaims copyright to this.\n\n    May you do good"
        );
        assert!(about_sqlite("/* Copyright somebody */").is_none());
    }
}
