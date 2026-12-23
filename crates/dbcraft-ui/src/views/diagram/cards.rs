use dbcraft_diagram::metrics::{
    self, HEADER_HEIGHT, NAME_FONT, NAME_INDENT, PADDING, ROW_HEIGHT, TITLE_FONT, TYPE_FONT,
};
use dbcraft_diagram::{Column, DiagramScene, Mark, Table};
use egui::{
    Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2,
};

use super::canvas::Highlight;
use super::look::{half_points, Detail, Look};
use super::marks;
use crate::theme::{self, icons, Icon};

const CORNER: f32 = 6.0;

/// Below this zoom no name fits and a table is just a block.
const MIN_NAMED_ZOOM: f32 = 0.15;

/// Letters of this height, in pixels of the screen, have room for a thicker stroke.
const MIN_BOLD_PIXELS: f32 = 20.0;

pub fn paint_all(
    ui: &Ui,
    painter: &Painter,
    look: &Look<'_>,
    scene: &DiagramScene,
    highlight: &Highlight,
    tables: &[usize],
) {
    if look.camera.zoom >= MIN_NAMED_ZOOM {
        for &table in tables {
            paint(ui, painter, look, scene, highlight, table);
        }
        return;
    }
    let mut mesh = Mesh::default();
    for &table in tables {
        let color = if highlight.selected == Some(table) {
            look.p.accent_fg
        } else {
            // Stronger than a card with a name: it has to stand out from the lines.
            look.faded(look.p.bg_active, highlight.fades_table(table))
        };
        mesh.add_colored_rect(look.rect(&scene.table_rects()[table]), color);
    }
    painter.add(Shape::mesh(mesh));
}

fn paint(
    ui: &Ui,
    painter: &Painter,
    look: &Look<'_>,
    scene: &DiagramScene,
    highlight: &Highlight,
    index: usize,
) {
    let table = &scene.graph().tables[index];
    let rect = look.rect(&scene.table_rects()[index]);
    let faded = highlight.fades_table(index);
    let selected = highlight.selected == Some(index);
    let p = look.p;
    let radius = CornerRadius::same(look.size(CORNER).clamp(1.0, 14.0) as u8);
    let border = if selected || highlight.focus == Some(index) {
        Stroke::new(2.0_f32, p.accent_fg)
    } else if table.mark != Mark::Same {
        Stroke::new(1.5_f32, look.faded(marks::color(p, table.mark), faded))
    } else {
        Stroke::new(1.0_f32, look.faded(p.bg_active, faded))
    };

    if look.detail == Detail::Names {
        let fill = if selected { p.accent_bg } else { p.bg_elevated };
        painter.rect(
            rect,
            radius,
            look.faded(fill, faded),
            border,
            StrokeKind::Inside,
        );
        paint_centered_name(painter, look, table, rect, faded);
        return;
    }

    painter.rect_filled(rect, radius, look.faded(p.bg_panel, faded));
    let mut header = rect;
    header.max.y = rect.top() + look.size(HEADER_HEIGHT);
    let header_radius = if table.columns.is_empty() {
        radius
    } else {
        CornerRadius {
            sw: 0,
            se: 0,
            ..radius
        }
    };
    let fill = if selected { p.accent_bg } else { p.bg_elevated };
    painter.rect_filled(header, header_radius, look.faded(fill, faded));
    paint_header(ui, painter, look, table, header, faded);

    // A table can be much taller than the window.
    let clip = painter.clip_rect();
    let row_height = look.size(ROW_HEIGHT);
    let row_at = |y: f32| ((y - header.bottom()) / row_height).max(0.0) as usize;
    let last = (row_at(clip.bottom()) + 1).min(table.columns.len());
    for (i, column) in table
        .columns
        .iter()
        .enumerate()
        .take(last)
        .skip(row_at(clip.top()))
    {
        let top = header.bottom() + i as f32 * row_height;
        let row = Rect::from_min_max(
            Pos2::new(rect.left(), top),
            Pos2::new(rect.right(), top + row_height),
        );
        if highlight.columns.contains(&(index, i)) {
            let inner = row.shrink2(Vec2::new(look.size(4.0), look.size(1.0)));
            painter.rect_filled(inner, look.size(4.0), p.accent_bg);
        }
        // In a new table everything is new.
        let shows_mark = table.mark != Mark::New;
        paint_column(ui, painter, look, (column, shows_mark), row, faded);
    }
    painter.rect_stroke(rect, radius, border, StrokeKind::Inside);
}

/// From far away the name takes the whole card. All the names share a size, and only the ones
/// that would not fit are smaller.
fn paint_centered_name(painter: &Painter, look: &Look<'_>, table: &Table, rect: Rect, faded: bool) {
    let common = (look.camera.zoom * 28.0).min(13.0);
    let widest = (rect.width() - 6.0) / (table.name.chars().count().max(1) as f32 * 0.57);
    let size = half_points(common.min(widest));
    if size < 5.0 {
        return;
    }
    let color = look.faded(look.p.text_primary, faded);
    let font = FontId::proportional(size);
    let name = format!("{}{}", marks::sign(table.mark), table.name);
    let galley = painter.layout_no_wrap(name, font, color);
    painter.galley(rect.center() - galley.size() * 0.5, galley, color);
}

fn paint_header(
    ui: &Ui,
    painter: &Painter,
    look: &Look<'_>,
    table: &Table,
    rect: Rect,
    faded: bool,
) {
    let p = look.p;
    let inner = rect.shrink2(Vec2::new(look.size(PADDING), 0.0));
    let mut room = inner.width();
    if let Some(label) = marks::table_label(table.mark) {
        let color = look.faded(marks::color(p, table.mark), faded);
        let font = FontId::monospace(look.font_size(TYPE_FONT - 1.0));
        let galley = painter.layout_no_wrap(label.to_string(), font, color);
        let size = galley.size();
        let pos = Pos2::new(inner.right() - size.x, inner.center().y - size.y * 0.5);
        painter.galley(pos, galley, color);
        room -= size.x + look.size(8.0);
    } else if !table.schema.is_empty() && look.detail == Detail::Types {
        let color = look.faded(p.text_secondary, faded);
        let font = FontId::monospace(look.font_size(TYPE_FONT));
        let name = look.size(metrics::title_width(&table.name));
        let galley = theme::elided(
            ui,
            &table.schema,
            font,
            color,
            (room - name).max(room * 0.3),
        );
        let size = galley.size();
        painter.galley(
            Pos2::new(inner.right() - size.x, inner.center().y - size.y * 0.5),
            galley,
            color,
        );
        room -= size.x + look.size(8.0);
    }
    let color = look.faded(p.text_primary, faded);
    let font = FontId::proportional(look.font_size(TITLE_FONT));
    let galley = theme::elided(ui, &table.name, font, color, room);
    let pos = Pos2::new(inner.left(), inner.center().y - galley.size().y * 0.5);
    // Inter comes in a single weight. Drawn twice it looks bolder, but text is placed on whole
    // pixels: with small letters, one more pixel looks like the name written twice.
    let pixel = 1.0 / ui.ctx().pixels_per_point();
    if look.font_size(TITLE_FONT) >= MIN_BOLD_PIXELS * pixel {
        painter.galley(pos + Vec2::new(pixel, 0.0), galley.clone(), color);
    }
    painter.galley(pos, galley, color);
}

fn paint_column(
    ui: &Ui,
    painter: &Painter,
    look: &Look<'_>,
    (column, shows_mark): (&Column, bool),
    row: Rect,
    faded: bool,
) {
    let p = look.p;
    let mark = Rect::from_center_size(
        Pos2::new(row.left() + look.size(18.0), row.center().y),
        Vec2::splat(look.size(13.0)),
    );
    if shows_mark {
        let center = Pos2::new(row.left() + look.size(6.0), row.center().y);
        marks::paint(painter, p, center, look.size(7.5), column.mark);
    }
    if column.primary_key {
        icons::paint_icon(painter, mark, Icon::Key, look.faded(p.warning, faded));
    } else if column.foreign_key {
        paint_reference_mark(painter, mark, look.faded(p.accent_fg, faded));
    }

    let mut room = row.width() - look.size(NAME_INDENT + PADDING);
    if look.detail == Detail::Types {
        let mut data_type = column.data_type.clone();
        if column.nullable {
            data_type.push('?');
        }
        let color = look.faded(p.text_muted, faded);
        let font = FontId::monospace(look.font_size(TYPE_FONT));
        let name = look.size(metrics::name_width(&column.name) + 8.0);
        let galley = theme::elided(ui, &data_type, font, color, (room - name).max(room * 0.45));
        let size = galley.size();
        painter.galley(
            Pos2::new(
                row.right() - look.size(PADDING) - size.x,
                row.center().y - size.y * 0.5,
            ),
            galley,
            color,
        );
        room -= size.x + look.size(8.0);
    }
    let color = look.faded(p.text_primary, faded);
    let font = FontId::proportional(look.font_size(NAME_FONT));
    let galley = theme::elided(ui, &column.name, font, color, room);
    let pos = Pos2::new(
        row.left() + look.size(NAME_INDENT),
        row.center().y - galley.size().y * 0.5,
    );
    let width = galley.size().x;
    painter.galley(pos, galley, color);
    if column.mark == Mark::Removed {
        let line = Stroke::new(1.0_f32, look.faded(p.danger, faded));
        painter.hline(pos.x..=pos.x + width, row.center().y, line);
    }
}

/// Foreign key: an arrow that leaves a point towards another table.
fn paint_reference_mark(painter: &Painter, rect: Rect, color: Color32) {
    let s = rect.width();
    let c = rect.center();
    let stroke = Stroke::new((s * 0.11).clamp(1.0, 1.75), color);
    let (left, right) = (c.x - s * 0.34, c.x + s * 0.36);
    painter.circle_filled(Pos2::new(left + s * 0.05, c.y), s * 0.12, color);
    painter.line_segment([Pos2::new(left, c.y), Pos2::new(right, c.y)], stroke);
    let head = vec![
        Pos2::new(right - s * 0.22, c.y - s * 0.2),
        Pos2::new(right, c.y),
        Pos2::new(right - s * 0.22, c.y + s * 0.2),
    ];
    painter.add(Shape::line(head, stroke));
}
