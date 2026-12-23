use dbcraft_diagram::{
    sample, to_mermaid, to_svg, Column, DiagramGraph, DiagramScene, Mark, Relation, SvgTheme, Table,
};

const HOSTILE: &str = "a\"b<script>&'c#%\\\n;";

fn hostile() -> DiagramGraph {
    let column = Column {
        name: HOSTILE.into(),
        data_type: "numeric(10,2)".into(),
        nullable: true,
        ..Column::default()
    };
    DiagramGraph {
        tables: vec![Table {
            mark: Mark::Same,
            schema: "mi esquema".into(),
            name: HOSTILE.into(),
            columns: vec![column],
        }],
        relations: vec![Relation {
            mark: Mark::Same,
            name: HOSTILE.into(),
            source: 0,
            source_columns: vec![0],
            target: 0,
            target_columns: vec![0],
        }],
    }
}

fn theme() -> SvgTheme {
    let color = || "#112233".to_string();
    SvgTheme {
        canvas: color(),
        card: color(),
        header: color(),
        border: color(),
        text: color(),
        muted: color(),
        line: color(),
        primary_key: color(),
        foreign_key: color(),
    }
}

/// Minimal well-formedness check: balanced tags and only known entities.
fn assert_well_formed(svg: &str) {
    let mut open = Vec::new();
    for piece in svg.split('<').skip(1) {
        let (tag, text) = piece.split_once('>').expect("every tag is closed");
        assert_eq!(tag.matches('"').count() % 2, 0, "{tag}");
        assert!(!text.contains('>'), "{text}");
        for entity in tag.split('&').skip(1).chain(text.split('&').skip(1)) {
            let known = ["amp;", "lt;", "gt;", "quot;", "#39;"];
            assert!(known.iter().any(|k| entity.starts_with(k)), "{entity}");
        }
        if let Some(name) = tag.strip_prefix('/') {
            assert_eq!(open.pop(), Some(name));
        } else if !tag.ends_with('/') {
            open.push(tag.split_whitespace().next().unwrap());
        }
    }
    assert!(open.is_empty(), "{open:?}");
}

#[test]
fn svg_escapes_names() {
    let svg = to_svg(&DiagramScene::build(hostile()), &theme());
    assert_well_formed(&svg);
    assert!(!svg.contains("<script>"));
    assert!(svg.contains("a&quot;b&lt;script&gt;&amp;&#39;c#%\\ ;"));
}

#[test]
fn svg_draws_every_table_and_relation() {
    let graph = sample::workshop();
    let (tables, relations) = (graph.tables.len(), graph.relations.len());
    let svg = to_svg(&DiagramScene::build(graph), &theme());
    assert_well_formed(&svg);
    assert_eq!(svg.matches("<title>").count(), tables + relations);
    assert!(svg.contains(">lineas_pedido</text>"));
}

#[test]
fn mermaid_escapes_names() {
    let text = to_mermaid(&hostile());
    let name = "\"mi esquema.a#quot;b#lt;script#gt;#38;'c#35;#37;#92; #59;\"";
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines[0], "erDiagram");
    assert_eq!(lines[1], format!("{name} {{"));
    // The original goes in the comment, since the name itself cannot be quoted.
    let (words, comment) = lines[2].split_once(" \"").unwrap();
    assert_eq!(words, "numeric(10_2) a_b_script___c_____");
    assert!(comment.starts_with("a#quot;b") && comment.ends_with("numeric(10,2) · NULL\""));
    assert!(lines[4].starts_with(&format!("{name} |o--o{{ {name} : ")));
    assert_eq!(lines.len(), 5);
}

#[test]
fn mermaid_shows_keys_and_cardinality() {
    let text = to_mermaid(&sample::workshop());
    assert!(text.contains("        bigint id PK\n"));
    assert!(text.contains("        bigint pedido_id PK, FK\n"));
    assert!(text.contains("\"personas.clientes\" ||--o{ \"ventas.pedidos\""));
    assert!(text.contains("\"ventas.presupuestos\" |o--o| \"ventas.pedidos\""));
}

#[test]
fn mermaid_survives_empty_names() {
    let mut graph = hostile();
    graph.tables[0].columns[0] = Column::default();
    graph.relations[0].name.clear();
    let text = to_mermaid(&graph);
    assert!(text.contains("tipo columna"));
    assert!(text.trim_end().ends_with(": \" \""));
}
