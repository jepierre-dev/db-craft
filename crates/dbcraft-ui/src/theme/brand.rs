use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Vec2};

const LID: Color32 = Color32::from_rgb(0xFF, 0xB0, 0x20);
const UPPER: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x2B);
const LOWER: Color32 = Color32::from_rgb(0x30, 0x6F, 0xEB);

/// Side of the square the coordinates below refer to, the same as in `assets/branding/logo.svg`.
const VIEW_BOX: f32 = 256.0;

/// Paints the DB Craft logo: a database cylinder made of two pieces held by a dovetail joint.
///
/// Drawn as vectors so it stays sharp at any size. Each piece is built from convex shapes of the
/// same color that overlap, because shapes that only touch leave a visible seam.
pub fn paint_brand_logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    for shape in logo_shapes(rect) {
        ui.painter().add(shape);
    }
}

fn logo_shapes(rect: Rect) -> Vec<Shape> {
    let scale = rect.width() / VIEW_BOX;
    let at = |(x, y): (f32, f32)| rect.min + Vec2::new(x, y) * scale;
    let polygon = |points: &[(f32, f32)], fill| {
        let points: Vec<Pos2> = points.iter().copied().map(at).collect();
        Shape::convex_polygon(points, fill, Stroke::NONE)
    };
    let block = |left, top, right, bottom, fill| {
        polygon(
            &[(left, top), (right, top), (right, bottom), (left, bottom)],
            fill,
        )
    };
    let disc =
        |y, fill| Shape::ellipse_filled(at((128.0, y)), Vec2::new(108.0, 30.0) * scale, fill);

    vec![
        // Lower piece, with the socket.
        disc(210.0, LOWER),
        block(20.0, 184.0, 236.0, 210.0, LOWER),
        block(20.0, 120.0, 47.3, 210.0, LOWER),
        block(208.7, 120.0, 236.0, 210.0, LOWER),
        polygon(
            &[(20.0, 120.0), (79.3, 120.0), (47.3, 184.0), (20.0, 184.0)],
            LOWER,
        ),
        polygon(
            &[
                (176.7, 120.0),
                (236.0, 120.0),
                (236.0, 184.0),
                (208.7, 184.0),
            ],
            LOWER,
        ),
        // Upper piece, with the tail.
        block(20.0, 46.0, 236.0, 106.0, UPPER),
        block(102.0, 46.0, 154.0, 170.0, UPPER),
        polygon(
            &[
                (102.0, 106.0),
                (154.0, 106.0),
                (186.0, 170.0),
                (70.0, 170.0),
            ],
            UPPER,
        ),
        disc(46.0, LID),
    ]
}
