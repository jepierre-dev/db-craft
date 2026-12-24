use std::fmt::Write;

use crate::geometry::{Point, Rect};
use crate::graph::Table;
use crate::metrics::{self, HEADER_HEIGHT, NAME_INDENT, PADDING, ROW_HEIGHT};
use crate::scene::DiagramScene;

const MARGIN: f32 = 40.0;
const CORNER: f32 = 6.0;

/// Colors as SVG writes them, e.g. `#1E1F22`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgTheme {
    pub canvas: String,
    pub card: String,
    pub header: String,
    pub border: String,
    pub text: String,
    pub muted: String,
    pub line: String,
    pub primary_key: String,
    pub foreign_key: String,
}

/// Standalone SVG file with the whole diagram, as it is arranged now.
pub fn to_svg(scene: &DiagramScene, theme: &SvgTheme) -> String {
    let view = scene.bounds().expanded(MARGIN);
    let (w, h) = (view.width(), view.height());
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" \
         viewBox=\"{} {} {w} {h}\" font-family=\"Inter, 'Segoe UI', sans-serif\" \
         font-size=\"{}\">",
        view.min.x,
        view.min.y,
        metrics::NAME_FONT
    );
    let _ = writeln!(
        out,
        "<rect x=\"{}\" y=\"{}\" width=\"{w}\" height=\"{h}\" fill=\"{}\"/>",
        view.min.x,
        view.min.y,
        escape(&theme.canvas)
    );

    let _ = writeln!(
        out,
        "<g fill=\"none\" stroke=\"{}\" stroke-width=\"1.4\">",
        escape(&theme.line)
    );
    let graph = scene.graph();
    for (i, relation) in graph.relations.iter().enumerate() {
        if graph.is_valid(relation) {
            let path = rounded_path(scene.route(i));
            let foot = end_marks(scene.route(i), graph.is_one_to_one(relation));
            let title = escape(&relation.name);
            let _ = writeln!(
                out,
                "<path d=\"{path}{foot}\"><title>{title}</title></path>"
            );
        }
    }
    out.push_str("</g>\n");

    for (table, rect) in graph.tables.iter().zip(scene.table_rects()) {
        write_table(&mut out, table, rect, theme);
    }
    out.push_str("</svg>\n");
    out
}

fn write_table(out: &mut String, table: &Table, rect: &Rect, theme: &SvgTheme) {
    let (x, y, w, h) = (rect.min.x, rect.min.y, rect.width(), rect.height());
    let [card, header, border, text, muted] = [
        &theme.card,
        &theme.header,
        &theme.border,
        &theme.text,
        &theme.muted,
    ]
    .map(|c| escape(c));
    let _ = writeln!(
        out,
        "<g><title>{}</title>\n\
         <rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{CORNER}\" fill=\"{card}\"/>",
        escape(&table.qualified_name())
    );
    // Header with only its upper corners rounded, unless it is the whole card.
    let low = if table.columns.is_empty() {
        CORNER
    } else {
        0.0
    };
    let _ = writeln!(
        out,
        "<path fill=\"{header}\" d=\"M{x} {}v{}q0 {low} {low} {low}h{}q{low} 0 {low} -{low}v-{}\
         q0 -{CORNER} -{CORNER} -{CORNER}h-{}q-{CORNER} 0 -{CORNER} {CORNER}z\"/>",
        y + CORNER,
        HEADER_HEIGHT - CORNER - low,
        w - low * 2.0,
        HEADER_HEIGHT - CORNER - low,
        w - CORNER * 2.0,
    );
    let _ = writeln!(
        out,
        "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{CORNER}\" fill=\"none\" \
         stroke=\"{border}\"/>"
    );

    let title_y = y + HEADER_HEIGHT * 0.5 + 4.5;
    let room = w - PADDING * 2.0;
    let schema = fit(&table.schema, room * 0.4, metrics::type_width);
    let title = fit(
        &table.name,
        room - metrics::type_width(&schema) - 8.0,
        metrics::title_width,
    );
    let _ = writeln!(
        out,
        "<text x=\"{}\" y=\"{title_y}\" fill=\"{text}\" font-size=\"{}\" font-weight=\"600\">{}</text>",
        x + PADDING,
        metrics::TITLE_FONT,
        escape(&title)
    );
    if !schema.is_empty() {
        write_right(out, x + w - PADDING, title_y, &muted, &schema);
    }

    for (i, column) in table.columns.iter().enumerate() {
        let middle = y + HEADER_HEIGHT + (i as f32 + 0.5) * ROW_HEIGHT;
        let mark = match (column.primary_key, column.foreign_key) {
            (true, _) => Some(("PK", &theme.primary_key)),
            (_, true) => Some(("FK", &theme.foreign_key)),
            _ => None,
        };
        if let Some((mark, color)) = mark {
            let _ = writeln!(
                out,
                "<text x=\"{}\" y=\"{}\" fill=\"{}\" font-size=\"9\" font-weight=\"600\">{mark}</text>",
                x + PADDING,
                middle + 3.5,
                escape(color)
            );
        }
        let mut data_type = column.data_type.clone();
        if column.nullable {
            data_type.push('?');
        }
        let room = w - NAME_INDENT - PADDING - 8.0;
        let data_type = fit(
            &data_type,
            (room - metrics::name_width(&column.name)).max(room * 0.45),
            metrics::type_width,
        );
        let name = fit(
            &column.name,
            room - metrics::type_width(&data_type),
            metrics::name_width,
        );
        let _ = writeln!(
            out,
            "<text x=\"{}\" y=\"{}\" fill=\"{text}\">{}</text>",
            x + NAME_INDENT,
            middle + 4.3,
            escape(&name)
        );
        write_right(out, x + w - PADDING, middle + 4.0, &muted, &data_type);
    }
    out.push_str("</g>\n");
}

fn write_right(out: &mut String, x: f32, y: f32, color: &str, text: &str) {
    let _ = writeln!(
        out,
        "<text x=\"{x}\" y=\"{y}\" fill=\"{color}\" font-size=\"{}\" text-anchor=\"end\" \
         font-family=\"'JetBrains Mono', Consolas, monospace\">{}</text>",
        metrics::TYPE_FONT,
        escape(text)
    );
}

fn rounded_path(points: &[Point]) -> String {
    let mut path = String::new();
    let Some(first) = points.first() else {
        return path;
    };
    let _ = write!(path, "M{} {}", first.x, first.y);
    for w in points.windows(3) {
        let (a, b, c) = (w[0], w[1], w[2]);
        let radius = 8.0_f32.min(distance(a, b) * 0.5).min(distance(b, c) * 0.5);
        let (from, to) = (towards(b, a, radius), towards(b, c, radius));
        let _ = write!(
            path,
            "L{} {}Q{} {} {} {}",
            from.x, from.y, b.x, b.y, to.x, to.y
        );
    }
    let last = points[points.len() - 1];
    let _ = write!(path, "L{} {}", last.x, last.y);
    path
}

/// Crow's foot on the side that repeats, a bar on the side that does not.
fn end_marks(points: &[Point], one_to_one: bool) -> String {
    let [first, second, ..] = points else {
        return String::new();
    };
    let (last, previous) = (points[points.len() - 1], points[points.len() - 2]);
    let bar = |end: Point, from: Point| {
        let x = end.x + 8.0 * (from.x - end.x).signum();
        format!("M{x} {}v10", end.y - 5.0)
    };
    let source = if one_to_one {
        bar(*first, *second)
    } else {
        let tip = first.x + 10.0 * (second.x - first.x).signum();
        let (x, y) = (first.x, first.y);
        format!("M{x} {}L{tip} {y}L{x} {}", y - 5.0, y + 5.0)
    };
    source + &bar(last, previous)
}

fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

/// Point at `by` from `from`. Only valid for horizontal and vertical stretches.
fn towards(from: Point, to: Point, by: f32) -> Point {
    let step = |a: f32, b: f32| if a == b { 0.0 } else { (b - a).signum() * by };
    Point::new(from.x + step(from.x, to.x), from.y + step(from.y, to.y))
}

/// Cuts the text with an ellipsis if it does not fit.
fn fit(text: &str, room: f32, width: fn(&str) -> f32) -> String {
    if width(text) <= room {
        return text.to_string();
    }
    let keep = (room / width("x")).floor() as usize;
    let mut cut: String = text.chars().take(keep.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Valid both in text and in attributes. XML forbids most control characters even escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}') => out.push(' '),
            c => out.push(c),
        }
    }
    out
}
