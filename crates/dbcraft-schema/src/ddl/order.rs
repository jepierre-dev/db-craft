use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use dbcraft_core::domain::schema::{ConstraintKind, OpaqueKind, QualifiedName, SchemaModel, Table};

use super::Node;
use crate::sql_text::identifiers;

/// Everything up to the views, each object after those it mentions. Dependencies come from the
/// SQL text, so they are also right for objects that only exist in the model.
pub(crate) fn creation_order(model: &SchemaModel) -> Vec<Node<'_>> {
    let mut nodes: Vec<Node> = Vec::new();
    nodes.extend(model.enums.iter().map(Node::Enum));
    nodes.extend(
        tables_by_reference(&model.tables)
            .into_iter()
            .map(Node::Table),
    );
    let opaque = model.opaque.iter();
    nodes.extend(
        opaque
            .filter(|o| o.kind <= OpaqueKind::MaterializedView)
            .map(Node::Opaque),
    );
    // A stable sort keeps the order of the tables, and then any tie follows it.
    nodes.sort_by_key(rank);

    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, node) in nodes.iter().enumerate() {
        if let Some(name) = mentioned_as(node) {
            by_name.entry(name).or_default().push(i);
        }
    }
    let depends_on = nodes.iter().enumerate().map(|(i, node)| {
        let mut found = HashSet::new();
        for name in text(node).iter().flat_map(|sql| identifiers(sql)) {
            found.extend(by_name.get(&name).into_iter().flatten().copied());
        }
        found.remove(&i);
        found
    });
    let depends_on: Vec<HashSet<usize>> = depends_on.collect();
    sorted(&depends_on).into_iter().map(|i| nodes[i]).collect()
}

/// Referenced tables first. It is only a preference: circular references cannot follow it.
fn tables_by_reference(tables: &[Table]) -> Vec<&Table> {
    let positions: HashMap<&QualifiedName, usize> = tables
        .iter()
        .enumerate()
        .map(|(i, t)| (&t.name, i))
        .collect();
    let depends_on: Vec<HashSet<usize>> = tables
        .iter()
        .enumerate()
        .map(|(i, table)| {
            let targets = table.foreign_keys().map(|(_, fk)| &fk.referenced_table);
            let targets = targets.filter_map(|name| positions.get(name).copied());
            targets.filter(|&target| target != i).collect()
        })
        .collect();
    sorted(&depends_on)
        .into_iter()
        .map(|i| &tables[i])
        .collect()
}

/// Topological order preferring lower positions. A cycle is broken at its lowest position.
fn sorted(depends_on: &[HashSet<usize>]) -> Vec<usize> {
    let mut pending: Vec<usize> = depends_on.iter().map(HashSet::len).collect();
    let mut dependents = vec![Vec::new(); depends_on.len()];
    for (i, targets) in depends_on.iter().enumerate() {
        for &target in targets {
            dependents[target].push(i);
        }
    }
    let mut ready: BinaryHeap<Reverse<usize>> = (0..depends_on.len())
        .filter(|&i| pending[i] == 0)
        .map(Reverse)
        .collect();
    let mut done = vec![false; depends_on.len()];
    let mut order = Vec::with_capacity(depends_on.len());
    let mut first_left = 0;
    while order.len() < depends_on.len() {
        let next = match ready.pop() {
            Some(Reverse(i)) => i,
            None => {
                while done[first_left] {
                    first_left += 1;
                }
                first_left
            }
        };
        if std::mem::replace(&mut done[next], true) {
            continue;
        }
        order.push(next);
        for &dependent in &dependents[next] {
            pending[dependent] -= 1;
            if pending[dependent] == 0 && !done[dependent] {
                ready.push(Reverse(dependent));
            }
        }
    }
    order
}

fn rank(node: &Node) -> OpaqueKind {
    match node {
        Node::Enum(_) => OpaqueKind::Type,
        Node::Table(_) => OpaqueKind::Table,
        Node::Opaque(object) => object.kind.clone(),
    }
}

fn mentioned_as(node: &Node) -> Option<String> {
    match node {
        Node::Enum(e) => Some(e.name.name.clone()),
        Node::Table(t) => Some(t.name.name.clone()),
        // Schemas and extensions always go first, and their names appear everywhere.
        Node::Opaque(o) if o.kind <= OpaqueKind::Extension => None,
        // Functions are named with their arguments.
        Node::Opaque(o) => o.name.name.split('(').next().map(str::to_string),
    }
}

fn text<'a>(node: &Node<'a>) -> Vec<&'a str> {
    match node {
        Node::Enum(_) => Vec::new(),
        Node::Opaque(object) => object.definition.as_deref().into_iter().collect(),
        Node::Table(table) => {
            let columns = table.columns.iter().flat_map(|c| {
                let generated = c.generated.as_ref().map(|g| g.expression.as_str());
                [
                    Some(c.column_type.native.as_str()),
                    c.default.as_deref(),
                    generated,
                    c.collation.as_deref(),
                ]
            });
            let checks = table.constraints.iter().map(|c| match &c.kind {
                ConstraintKind::Check { expression } => Some(expression.as_str()),
                _ => None,
            });
            columns.chain(checks).flatten().collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[usize]) -> HashSet<usize> {
        items.iter().copied().collect()
    }

    #[test]
    fn dependencies_go_first_and_cycles_do_not_block_the_rest() {
        assert_eq!(sorted(&[set(&[2]), set(&[]), set(&[1])]), [1, 2, 0]);
        // 0 and 1 need each other, and 2 needs both.
        let order = sorted(&[set(&[1]), set(&[0]), set(&[0, 1])]);
        assert_eq!(order, [0, 1, 2]);
    }
}
