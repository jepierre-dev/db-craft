use std::fmt::Write;

use crate::graph::{Column, DiagramGraph};

/// Mermaid `erDiagram`. It has no positions: whoever renders it arranges the tables again.
pub fn to_mermaid(graph: &DiagramGraph) -> String {
    let mut out = String::from("erDiagram\n");
    for table in &graph.tables {
        let name = quoted(&table.qualified_name());
        if table.columns.is_empty() {
            let _ = writeln!(out, "    {name}");
            continue;
        }
        let _ = writeln!(out, "    {name} {{");
        for column in &table.columns {
            write_column(&mut out, column);
        }
        out.push_str("    }\n");
    }
    for relation in graph.relations.iter().filter(|r| graph.is_valid(r)) {
        let target = quoted(&graph.tables[relation.target].qualified_name());
        let source = quoted(&graph.tables[relation.source].qualified_name());
        let one = if graph.is_optional(relation) {
            "|o"
        } else {
            "||"
        };
        let many = if graph.is_one_to_one(relation) {
            "o|"
        } else {
            "o{"
        };
        let label = quoted(&relation.name);
        let _ = writeln!(out, "    {target} {one}--{many} {source} : {label}");
    }
    out
}

fn write_column(out: &mut String, column: &Column) {
    let data_type = word(&column.data_type, "tipo");
    let name = word(&column.name, "columna");
    let _ = write!(out, "        {data_type} {name}");
    let keys: Vec<&str> = [
        (column.primary_key, "PK"),
        (column.foreign_key, "FK"),
        (column.unique, "UK"),
    ]
    .into_iter()
    .filter_map(|(set, key)| set.then_some(key))
    .collect();
    if !keys.is_empty() {
        let _ = write!(out, " {}", keys.join(", "));
    }

    // What the grammar does not let through goes in the comment, so nothing gets lost.
    let mut notes = Vec::new();
    if name != column.name {
        notes.push(column.name.as_str());
    }
    if data_type != column.data_type && !column.data_type.is_empty() {
        notes.push(column.data_type.as_str());
    }
    if column.nullable {
        notes.push("NULL");
    }
    if !notes.is_empty() {
        let _ = write!(out, " {}", quoted(&notes.join(" · ")));
    }
    out.push('\n');
}

/// Types and columns admit only a few characters and cannot be quoted.
fn word(text: &str, fallback: &str) -> String {
    let mut word: String = text
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')' | '[' | ']') => c,
            _ => '_',
        })
        .collect();
    if word.is_empty() {
        return fallback.to_string();
    }
    let starts_well = word.starts_with(|c: char| c.is_ascii_alphabetic());
    // A name like `PK_id` would be read as the mark `PK` followed by something else.
    let looks_like_key = ["PK", "FK", "UK"].iter().any(|k| word.starts_with(k));
    if !starts_well || looks_like_key {
        word.insert_str(0, "c_");
    }
    word
}

/// Quoted text, where special characters are written as Mermaid entities (`#quot;`, `#37;`).
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("#quot;"),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            '#' | '%' | '\\' | '&' | ';' | '`' => {
                let _ = write!(out, "#{};", c as u32);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    if text.is_empty() {
        out.push(' ');
    }
    out.push('"');
    out
}
