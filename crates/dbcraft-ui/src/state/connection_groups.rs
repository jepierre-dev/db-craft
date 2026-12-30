//! The folders of the explorer, for every list of connections: the same ones, in the same order.
use std::collections::BTreeMap;

use dbcraft_core::ConnectionConfig;

pub const NO_GROUP: &str = "Sin grupo";
/// The known environments go first, in this order.
pub const GROUPS: [&str; 4] = ["Producción", "Staging", "Desarrollo", "Local"];

/// The group of a connection, if it has one.
pub fn group_of(config: &ConnectionConfig) -> Option<&str> {
    let group = config.group.as_deref().map(str::trim);
    group.filter(|group| !group.is_empty())
}

/// Tells two connections with the same name apart.
pub fn with_group(name: &str, group: Option<&str>) -> String {
    match group {
        Some(group) => format!("{name} · {group}"),
        None => name.to_string(),
    }
}

/// Each group with its connections, which keep their order. The ones without a group go last.
pub fn in_groups<'a, T>(
    all: impl IntoIterator<Item = &'a T>,
    group: impl Fn(&'a T) -> Option<&'a str>,
) -> Vec<(&'a str, Vec<&'a T>)> {
    let mut groups: BTreeMap<(usize, &str), Vec<&T>> = BTreeMap::new();
    for item in all {
        let name = group(item).unwrap_or(NO_GROUP);
        let order = match GROUPS.iter().position(|g| *g == name) {
            Some(idx) => idx,
            None if name == NO_GROUP => GROUPS.len() + 1,
            None => GROUPS.len(),
        };
        groups.entry((order, name)).or_default().push(item);
    }
    let groups = groups.into_iter();
    groups.map(|((_, name), items)| (name, items)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environments_go_first_and_no_group_last() {
        let all = [
            ("a", None),
            ("b", Some("Zeta")),
            ("c", Some("Local")),
            ("d", Some("Clientes")),
            ("e", Some("Producción")),
            ("f", Some("Clientes")),
        ];
        let groups = in_groups(&all, |(_, group)| *group).into_iter();
        let found: Vec<_> = groups
            .map(|(name, items)| (name, items.iter().map(|(n, _)| *n).collect::<String>()))
            .collect();
        let expected = [
            ("Producción", "e"),
            ("Local", "c"),
            ("Clientes", "df"),
            ("Zeta", "b"),
            (NO_GROUP, "a"),
        ];
        assert_eq!(
            found,
            expected.map(|(name, items)| (name, items.to_string()))
        );
    }

    #[test]
    fn a_blank_group_is_none() {
        let mut config = ConnectionConfig::sqlite_file("x", "x.db");
        for (group, expected) in [(None, None), (Some("  "), None), (Some(" A "), Some("A"))] {
            config.group = group.map(str::to_string);
            assert_eq!(group_of(&config), expected);
        }
        assert_eq!(with_group("x", Some("A")), "x · A");
        assert_eq!(with_group("x", None), "x");
    }
}
