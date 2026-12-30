//! The standard library of Rust is inside the programs too, and it is not in `Cargo.lock`. The compiler
//! comes with a page with its notices, made by the Rust project.

use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

pub struct StandardLibrary {
    pub compiler: String,
    pub about: String,
    pub crates: Vec<Crate>,
}

pub struct Crate {
    /// With its version.
    pub name: String,
    pub licence: String,
    pub texts: Vec<String>,
}

/// Where it should be.
pub fn page() -> Result<PathBuf, Box<dyn Error>> {
    let sysroot = PathBuf::from(rustc(&["--print", "sysroot"])?);
    Ok(sysroot.join("share/doc/rust/COPYRIGHT-library.html"))
}

pub fn read() -> Result<StandardLibrary, Box<dyn Error>> {
    let page = page()?;
    let page =
        std::fs::read_to_string(&page).map_err(|err| format!("{}: {err}", page.display()))?;
    let (about, crates) = parse(&page).ok_or("COPYRIGHT-library.html has another format")?;
    Ok(StandardLibrary {
        compiler: rustc(&["--version"])?,
        about,
        crates,
    })
}

fn rustc(arguments: &[&str]) -> Result<String, Box<dyn Error>> {
    let rustc = std::env::var_os("RUSTC").unwrap_or("rustc".into());
    let done = Command::new(rustc).args(arguments).output()?;
    if !done.status.success() {
        return Err("rustc does not answer".into());
    }
    Ok(String::from_utf8(done.stdout)?.trim().to_string())
}

fn parse(page: &str) -> Option<(String, Vec<Crate>)> {
    let (about, crates) = page.split_once("<h2 id=\"out-of-tree-dependencies\">")?;
    let (_, about) = about.split_once("<h2 id=\"longer-version\">Longer version</h2>")?;
    let lines = plain(about);
    let lines: Vec<_> = lines
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let crates: Option<Vec<_>> = crates.split("<h3>").skip(1).map(one_crate).collect();
    let crates = crates.filter(|crates| !crates.is_empty())?;
    Some((lines.join("\n"), crates))
}

fn one_crate(part: &str) -> Option<Crate> {
    let (name, rest) = part.split_once("</h3>")?;
    let (_, licence) = rest.split_once("<b>License:</b>")?;
    let texts = rest.split("<pre>").skip(1);
    Some(Crate {
        // Before the name there is a drawing of a box.
        name: name.split_whitespace().last()?.to_string(),
        licence: plain(licence.split_once("</p>")?.0).trim().to_string(),
        texts: texts
            .map(|text| Some(plain(text.split_once("</pre>")?.0)))
            .collect::<Option<_>>()?,
    })
}

/// Without tags. The page writes every `<` of a text as `&#60;`.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut parts = html.split('<');
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        out.push_str(part.split_once('>').map_or(part, |(_, text)| text));
    }
    for (code, character) in [
        ("&#60;", "<"),
        ("&lt;", "<"),
        ("&#62;", ">"),
        ("&gt;", ">"),
        ("&#34;", "\""),
        ("&quot;", "\""),
        ("&#39;", "'"),
        // The last one, or it would make new codes.
        ("&#38;", "&"),
        ("&amp;", "&"),
    ] {
        out = out.replace(code, character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_page() {
        let page =
            "<h2 id=\"longer-version\">Longer version</h2>\n<p>By <a href=\"x\">many</a></p>\n\
                    <h2 id=\"out-of-tree-dependencies\">Others</h2><h3>📦 one-1.0.0</h3>\
                    <p><b>License:</b> MIT</p><pre>\nA &#60;b&#62; &#38;lt;\n</pre>\
                    <h3>📦 two-2.0.0</h3><p><b>License:</b> ISC</p>";
        let (about, crates) = parse(page).unwrap();
        assert_eq!(about, "By many");
        assert_eq!(crates[0].name, "one-1.0.0");
        assert_eq!(crates[0].licence, "MIT");
        assert_eq!(crates[0].texts, ["\nA <b> &lt;\n"]);
        assert!(crates[1].name == "two-2.0.0" && crates[1].texts.is_empty());
        assert!(parse("<html></html>").is_none());
    }
}
