/// File name of a path, which is what identifies a SQLite database at a glance.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn it_works_with_either_separator() {
        assert_eq!(file_name(r"C:\datos\tienda.sqlite"), "tienda.sqlite");
        assert_eq!(file_name("/srv/db/tienda.sqlite"), "tienda.sqlite");
        assert_eq!(file_name(":memory:"), ":memory:");
        assert_eq!(file_name(""), "");
    }

    #[test]
    fn the_state_does_not_know_the_views() {
        fn look(folder: &Path) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    look(&path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let views = concat!("crate::", "views");
                assert!(!text.contains(views), "{}", path.display());
            }
        }
        look(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/state"));
    }
}
