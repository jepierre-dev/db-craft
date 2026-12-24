use super::Link;

/// Tables connected to each other, directly or not.
#[derive(Clone, Debug, Default)]
pub(crate) struct Group {
    /// Ascending.
    pub tables: Vec<usize>,
    pub links: Vec<Link>,
}

impl Group {
    /// Position of a table inside the group.
    pub fn local(&self, table: usize) -> usize {
        self.tables
            .binary_search(&table)
            .expect("the links of a group only join its own tables")
    }
}

/// Groups in the order of their first table.
pub(crate) fn split(tables: usize, links: &[Link]) -> Vec<Group> {
    let mut parent: Vec<usize> = (0..tables).collect();
    for link in links {
        let (a, b) = (
            root(&mut parent, link.child),
            root(&mut parent, link.parent),
        );
        // The lowest index leads, so the result does not depend on the order of the links.
        parent[a.max(b)] = a.min(b);
    }

    let mut position = vec![usize::MAX; tables];
    let mut groups: Vec<Group> = Vec::new();
    for table in 0..tables {
        let leader = root(&mut parent, table);
        if position[leader] == usize::MAX {
            position[leader] = groups.len();
            groups.push(Group::default());
        }
        groups[position[leader]].tables.push(table);
    }
    for link in links {
        let leader = root(&mut parent, link.child);
        groups[position[leader]].links.push(*link);
    }
    groups
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}
