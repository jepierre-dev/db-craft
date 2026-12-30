use std::f32::consts::TAU;

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};

/// Crisp anti-aliased vector icons modeled after JetBrains ExpUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Stop,
    Plus,
    Refresh,
    Search,
    Close,
    ChevronDown,
    Disconnect,
    Database,
    Schema,
    Table,
    View,
    Column,
    Key,
    Lightning,
    History,
    Structure,
    Agent,
    Diagram,
    Sun,
    Moon,
    Update,
}

/// Allocates a square slot of `size x size` and paints the vector icon centered inside.
pub fn draw_inline_icon(
    ui: &mut egui::Ui,
    size: f32,
    icon: Icon,
    color: Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_icon(ui.painter(), rect, icon, color);
    }
    response
}

/// Paints a vector icon centered inside `rect`.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let sw = (s * 0.11).clamp(1.2, 1.75);
    let stroke = Stroke::new(sw, color);

    match icon {
        Icon::Play => {
            let pts = vec![
                Pos2::new(c.x - s * 0.24, c.y - s * 0.34),
                Pos2::new(c.x + s * 0.36, c.y),
                Pos2::new(c.x - s * 0.24, c.y + s * 0.34),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Stop => {
            let r = Rect::from_center_size(c, Vec2::splat(s * 0.56));
            painter.rect_filled(r, CornerRadius::same(2), color);
        }
        Icon::Plus => {
            let d = s * 0.34;
            painter.line_segment([Pos2::new(c.x - d, c.y), Pos2::new(c.x + d, c.y)], stroke);
            painter.line_segment([Pos2::new(c.x, c.y - d), Pos2::new(c.x, c.y + d)], stroke);
        }
        // An arrow that comes down to a tray.
        Icon::Update => {
            let tip = Pos2::new(c.x, c.y + s * 0.14);
            painter.line_segment([Pos2::new(c.x, c.y - s * 0.38), tip], stroke);
            for side in [-1.0, 1.0] {
                let wing = Pos2::new(c.x + side * s * 0.2, c.y - s * 0.07);
                painter.line_segment([wing, tip], stroke);
            }
            let (left, right) = (c.x - s * 0.36, c.x + s * 0.36);
            let (top, bottom) = (c.y + s * 0.16, c.y + s * 0.38);
            let tray = [
                Pos2::new(left, top),
                Pos2::new(left, bottom),
                Pos2::new(right, bottom),
                Pos2::new(right, top),
            ];
            painter.add(Shape::line(tray.to_vec(), stroke));
        }
        Icon::Close => {
            let d = s * 0.27;
            painter.line_segment(
                [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
                stroke,
            );
        }
        Icon::ChevronDown => {
            let (dx, dy) = (s * 0.30, s * 0.15);
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - dx, c.y - dy),
                    Pos2::new(c.x, c.y + dy),
                    Pos2::new(c.x + dx, c.y - dy),
                ],
                stroke,
            ));
        }
        Icon::Refresh => {
            let r = s * 0.33;
            let steps = 16;
            let start_ang = -0.35_f32;
            let end_ang = TAU * 0.78;
            let pts: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let t = i as f32 / steps as f32;
                    let a = start_ang + (end_ang - start_ang) * t;
                    Pos2::new(c.x + r * a.cos(), c.y + r * a.sin())
                })
                .collect();
            painter.add(Shape::line(pts, stroke));

            // Arrowhead near top-right
            let tip = Pos2::new(c.x + r * start_ang.cos(), c.y + r * start_ang.sin());
            painter.line_segment([tip, Pos2::new(tip.x - s * 0.20, tip.y - s * 0.04)], stroke);
            painter.line_segment([tip, Pos2::new(tip.x + s * 0.02, tip.y - s * 0.21)], stroke);
        }
        Icon::Search => {
            let center = Pos2::new(c.x - s * 0.09, c.y - s * 0.09);
            let r = s * 0.26;
            painter.circle_stroke(center, r, stroke);
            let handle_start = Pos2::new(center.x + r * 0.72, center.y + r * 0.72);
            let handle_end = Pos2::new(c.x + s * 0.35, c.y + s * 0.35);
            painter.line_segment([handle_start, handle_end], stroke);
        }
        Icon::Disconnect => {
            // Power / disconnect symbol: open ring + top vertical bar
            let r = s * 0.32;
            let steps = 16;
            let start_ang = -std::f32::consts::FRAC_PI_2 + 0.55;
            let end_ang = -std::f32::consts::FRAC_PI_2 + TAU - 0.55;
            let pts: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let t = i as f32 / steps as f32;
                    let a = start_ang + (end_ang - start_ang) * t;
                    Pos2::new(c.x + r * a.cos(), c.y + s * 0.04 + r * a.sin())
                })
                .collect();
            painter.add(Shape::line(pts, stroke));
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - s * 0.38),
                    Pos2::new(c.x, c.y - s * 0.04),
                ],
                stroke,
            );
        }
        Icon::Database => {
            // Classic 3-tier DataGrip cylinder
            let rx = s * 0.33;
            let ry = s * 0.12;
            let top_y = c.y - s * 0.26;
            let mid_y = c.y;
            let bot_y = c.y + s * 0.26;

            // Top ellipse
            painter.add(Shape::closed_line(
                ellipse_pts(c.x, top_y, rx, ry, 16),
                stroke,
            ));
            // Left and right vertical sides
            painter.line_segment(
                [Pos2::new(c.x - rx, top_y), Pos2::new(c.x - rx, bot_y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + rx, top_y), Pos2::new(c.x + rx, bot_y)],
                stroke,
            );
            // Middle and bottom arcs
            painter.add(Shape::line(
                half_ellipse_bottom(c.x, mid_y, rx, ry, 10),
                stroke,
            ));
            painter.add(Shape::line(
                half_ellipse_bottom(c.x, bot_y, rx, ry, 10),
                stroke,
            ));
        }
        Icon::Schema => {
            // Clean folder outline
            let left = c.x - s * 0.36;
            let right = c.x + s * 0.36;
            let top = c.y - s * 0.26;
            let tab_y = c.y - s * 0.14;
            let bot = c.y + s * 0.28;
            let pts = vec![
                Pos2::new(left, top),
                Pos2::new(c.x - s * 0.06, top),
                Pos2::new(c.x + s * 0.02, tab_y),
                Pos2::new(right, tab_y),
                Pos2::new(right, bot),
                Pos2::new(left, bot),
            ];
            painter.add(Shape::closed_line(pts, stroke));
        }
        Icon::Table => {
            let r = Rect::from_center_size(c, Vec2::new(s * 0.72, s * 0.64));
            let thin = Stroke::new((sw * 0.85).max(1.0), color);
            // Filled header strip
            let header = Rect::from_min_max(r.min, Pos2::new(r.max.x, r.min.y + r.height() * 0.30));
            painter.rect_filled(header, CornerRadius::same(1), color.gamma_multiply(0.35));
            painter.rect_stroke(r, CornerRadius::same(2), thin, egui::StrokeKind::Inside);
            // Horizontal grid lines
            let y1 = r.min.y + r.height() * 0.34;
            let y2 = r.min.y + r.height() * 0.67;
            painter.line_segment([Pos2::new(r.min.x, y1), Pos2::new(r.max.x, y1)], thin);
            painter.line_segment([Pos2::new(r.min.x, y2), Pos2::new(r.max.x, y2)], thin);
            // Vertical grid line
            let x1 = r.min.x + r.width() * 0.42;
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x1, r.max.y)], thin);
        }
        Icon::View => {
            // Sleek eye outline + pupil
            let rx = s * 0.38;
            let ry = s * 0.24;
            let top_pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let t = i as f32 / 10.0;
                    let x = c.x - rx + 2.0 * rx * t;
                    let y = c.y - ry * (std::f32::consts::PI * t).sin();
                    Pos2::new(x, y)
                })
                .collect();
            let bot_pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let t = i as f32 / 10.0;
                    let x = c.x - rx + 2.0 * rx * t;
                    let y = c.y + ry * (std::f32::consts::PI * t).sin();
                    Pos2::new(x, y)
                })
                .collect();
            painter.add(Shape::line(top_pts, stroke));
            painter.add(Shape::line(bot_pts, stroke));
            painter.circle_filled(c, s * 0.12, color);
        }
        Icon::Column => {
            // Crisp small diamond
            let d = s * 0.24;
            let pts = vec![
                Pos2::new(c.x, c.y - d),
                Pos2::new(c.x + d, c.y),
                Pos2::new(c.x, c.y + d),
                Pos2::new(c.x - d, c.y),
            ];
            painter.add(Shape::closed_line(pts, stroke));
        }
        Icon::Key => {
            let head = Pos2::new(c.x - s * 0.18, c.y);
            let r = s * 0.16;
            painter.circle_stroke(head, r, stroke);
            painter.line_segment(
                [Pos2::new(head.x + r, c.y), Pos2::new(c.x + s * 0.36, c.y)],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + s * 0.20, c.y),
                    Pos2::new(c.x + s * 0.20, c.y + s * 0.16),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + s * 0.33, c.y),
                    Pos2::new(c.x + s * 0.33, c.y + s * 0.13),
                ],
                stroke,
            );
        }
        Icon::Lightning => {
            let pts = vec![
                Pos2::new(c.x + s * 0.08, c.y - s * 0.38),
                Pos2::new(c.x - s * 0.26, c.y + s * 0.04),
                Pos2::new(c.x + s * 0.02, c.y + s * 0.04),
                Pos2::new(c.x - s * 0.08, c.y + s * 0.38),
                Pos2::new(c.x + s * 0.26, c.y - s * 0.04),
                Pos2::new(c.x - s * 0.02, c.y - s * 0.04),
            ];
            painter.add(Shape::closed_line(pts, stroke));
        }
        Icon::History => {
            let r = s * 0.34;
            painter.circle_stroke(c, r, stroke);
            painter.line_segment([c, Pos2::new(c.x, c.y - r * 0.55)], stroke);
            painter.line_segment([c, Pos2::new(c.x + r * 0.48, c.y + r * 0.22)], stroke);
        }
        Icon::Structure => {
            let x0 = c.x - s * 0.34;
            let x1 = c.x - s * 0.12;
            let x2 = c.x + s * 0.34;
            for offset in [-0.24_f32, 0.0, 0.24] {
                let y = c.y + s * offset;
                painter.circle_filled(Pos2::new(x0 + s * 0.06, y), s * 0.065, color);
                painter.line_segment([Pos2::new(x1, y), Pos2::new(x2, y)], stroke);
            }
        }
        Icon::Agent => {
            // A head with its antenna.
            let head = Rect::from_center_size(
                Pos2::new(c.x, c.y + s * 0.10),
                Vec2::new(s * 0.80, s * 0.56),
            );
            let radius = CornerRadius::same((s * 0.16) as u8);
            painter.rect_stroke(head, radius, stroke, egui::StrokeKind::Middle);
            let top = Pos2::new(c.x, c.y - s * 0.38);
            painter.line_segment([top, Pos2::new(c.x, head.top())], stroke);
            painter.circle_filled(top, s * 0.08, color);
            for x in [-0.17, 0.17] {
                let eye = Pos2::new(c.x + s * x, head.center().y);
                painter.circle_filled(eye, s * 0.075, color);
            }
        }
        Icon::Diagram => {
            // One table joined to two others.
            let half = Vec2::new(s * 0.15, s * 0.12);
            let left = Pos2::new(c.x - s * 0.26, c.y);
            let thin = Stroke::new((sw * 0.85).max(1.0), color);
            let bend = c.x + s * 0.02;
            for side in [-1.0_f32, 1.0] {
                let right = Pos2::new(c.x + s * 0.27, c.y + side * s * 0.25);
                painter.add(Shape::line(
                    vec![
                        Pos2::new(left.x + half.x, left.y),
                        Pos2::new(bend, left.y),
                        Pos2::new(bend, right.y),
                        Pos2::new(right.x - half.x, right.y),
                    ],
                    thin,
                ));
                let table = Rect::from_center_size(right, half * 2.0);
                painter.rect_stroke(table, CornerRadius::same(1), thin, egui::StrokeKind::Inside);
            }
            let table = Rect::from_center_size(left, half * 2.0);
            painter.rect_filled(table, CornerRadius::same(1), color);
        }
        Icon::Sun => {
            // Solid core and detached rays: an outlined core reads as a gear at 15px.
            painter.circle_filled(c, s * 0.19, color);
            let ray = Stroke::new(sw * 0.9, color);
            for i in 0..8 {
                let a = i as f32 * (TAU / 8.0);
                let p0 = Pos2::new(c.x + a.cos() * s * 0.33, c.y + a.sin() * s * 0.33);
                let p1 = Pos2::new(c.x + a.cos() * s * 0.47, c.y + a.sin() * s * 0.47);
                painter.line_segment([p0, p1], ray);
            }
        }
        Icon::Moon => {
            // Crescent: a disc minus a second disc shifted up and to the right. Both arcs meet
            // at the tips, which lie on the perpendicular to that shift.
            let (r, shift) = (s * 0.38, s * 0.24);
            let towards = -TAU / 8.0;
            let half_gap = (shift * 0.5 / r).acos();
            let arc = |center: Pos2, from: f32, to: f32| {
                (0..=18).map(move |i| {
                    let a = from + (to - from) * i as f32 / 18.0;
                    Pos2::new(center.x + r * a.cos(), center.y + r * a.sin())
                })
            };
            let cut = c + Vec2::angled(towards) * shift;
            let opposite = towards + TAU * 0.5;
            let outer = arc(c, towards + half_gap, towards + TAU - half_gap);
            let inner = arc(cut, opposite + half_gap, opposite - half_gap);
            painter.add(egui::Shape::closed_line(
                outer.chain(inner).collect(),
                stroke,
            ));
        }
    }
}

fn ellipse_pts(cx: f32, cy: f32, rx: f32, ry: f32, steps: usize) -> Vec<Pos2> {
    (0..steps)
        .map(|i| {
            let a = (i as f32 / steps as f32) * TAU;
            Pos2::new(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

fn half_ellipse_bottom(cx: f32, cy: f32, rx: f32, ry: f32, steps: usize) -> Vec<Pos2> {
    (0..=steps)
        .map(|i| {
            let a = (i as f32 / steps as f32) * std::f32::consts::PI;
            Pos2::new(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}
