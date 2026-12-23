use std::collections::HashSet;

use super::lookup::unused_name;

/// Orders renames so that each new name is free by the time it is used. Swaps go through a
/// temporary name, as do changes of letter case, which SQLite takes for the same name.
pub(crate) fn rename_order(renames: &[(String, String)]) -> Vec<(String, String)> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let mut used: HashSet<String> = renames
        .iter()
        .flat_map(|(old, new)| [old.to_ascii_lowercase(), new.to_ascii_lowercase()])
        .collect();
    let mut pending = renames.to_vec();
    let mut ordered = Vec::new();
    while !pending.is_empty() {
        let is_free = |new: &str| !pending.iter().any(|(old, _)| same(old, new));
        match pending.iter().position(|(_, new)| is_free(new)) {
            Some(i) => ordered.push(pending.remove(i)),
            None => {
                let (old, new) = pending.remove(0);
                let temporary = unused_name("dbcraft_tmp", &used);
                used.insert(temporary.clone());
                ordered.push((old, temporary.clone()));
                pending.push((temporary, new));
            }
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(renames: &[(&str, &str)]) -> Vec<(String, String)> {
        let owned = renames.iter().map(|(a, b)| (a.to_string(), b.to_string()));
        rename_order(&owned.collect::<Vec<_>>())
    }

    #[test]
    fn names_are_free_when_they_are_needed() {
        let chain = order(&[("a", "b"), ("b", "c")]);
        assert_eq!(chain[0].0, "b");
        for swap in [&[("a", "b"), ("b", "a")][..], &[("Users", "users")]] {
            let steps = order(swap);
            assert_eq!(steps.len(), swap.len() + 1);
            assert_eq!(steps[0].1, "dbcraft_tmp");
            assert_eq!(steps.last().unwrap().0, "dbcraft_tmp");
        }
    }
}
