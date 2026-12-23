use super::{DiagramState, TableKey};

impl DiagramState {
    /// Tables of the drawing whose name contains the search, the ones that start with it first.
    pub fn matches(&self) -> Vec<usize> {
        search(&self.keys, &self.search)
    }

    /// The same among all the tables of the database, drawn or not.
    pub fn matches_in_database(&self) -> Vec<usize> {
        let source = self.source.as_ref();
        source.map_or_else(Vec::new, |s| search(&s.keys, &self.search))
    }
}

fn search(keys: &[TableKey], text: &str) -> Vec<usize> {
    let query = text.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(bool, String, usize)> = keys
        .iter()
        .enumerate()
        .filter_map(|(i, key)| {
            let name = key.name.to_lowercase();
            let full = format!("{}.{name}", key.schema.to_lowercase());
            full.contains(&query)
                .then(|| (!name.starts_with(&query), name, i))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, _, i)| i).collect()
}
