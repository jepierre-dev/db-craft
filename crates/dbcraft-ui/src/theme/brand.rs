use egui::{Color32, CornerRadius, FontId, Pos2, Sense, Stroke, Vec2};

/// Paints the DB Craft geometric brand logo (DataGrip-inspired silhouette in Rust-Orange,
/// Warm Amber, Cobalt Blue, and Vivid Cyan with a matte dark core, "DC" monogram, and bottom bar).
pub fn paint_brand_logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let radius = (size * 0.22).round().max(4.0) as u8;

    let orange = Color32::from_rgb(0xFF, 0x6B, 0x2B);
    let amber = Color32::from_rgb(0xFF, 0xB0, 0x20);
    let cyan = Color32::from_rgb(0x0E, 0xA5, 0xE9);
    let cobalt = Color32::from_rgb(0x25, 0x63, 0xEB);
    let core = Color32::from_rgb(0x0D, 0x10, 0x17);

    // Base vibrant tile
    painter.rect_filled(rect, CornerRadius::same(radius), amber);

    // Clipped facet accents (top-left orange, top-right cyan, bottom-left cobalt, bottom-right orange)
    let p_clipped = painter.with_clip_rect(rect);
    let l = rect.left();
    let r = rect.right();
    let t = rect.top();
    let b = rect.bottom();
    let w = rect.width();
    let h = rect.height();

    p_clipped.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l, t),
            Pos2::new(l + w * 0.56, t),
            Pos2::new(l + w * 0.22, b),
            Pos2::new(l, b),
        ],
        orange,
        Stroke::NONE,
    ));
    p_clipped.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l + w * 0.52, t),
            Pos2::new(r, t),
            Pos2::new(r, t + h * 0.58),
            Pos2::new(l + w * 0.45, t + h * 0.45),
        ],
        cyan,
        Stroke::NONE,
    ));
    p_clipped.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(l, t + h * 0.52),
            Pos2::new(l + w * 0.48, t + h * 0.55),
            Pos2::new(l + w * 0.35, b),
            Pos2::new(l, b),
        ],
        cobalt,
        Stroke::NONE,
    ));

    // Matte dark inner core
    let inset = size * 0.16;
    let core_rect = rect.shrink(inset);
    let core_radius = (size * 0.08).round().max(2.0) as u8;
    painter.rect_filled(core_rect, CornerRadius::same(core_radius), core);

    // Crisp white "DC" monogram
    let font_size = (size * 0.34).max(8.5);
    painter.text(
        Pos2::new(
            core_rect.left() + core_rect.width() * 0.11,
            core_rect.top() + core_rect.height() * 0.08,
        ),
        egui::Align2::LEFT_TOP,
        "DC",
        FontId::proportional(font_size),
        Color32::WHITE,
    );

    // Signature white bottom-left bar
    let bar_h = (size * 0.075).max(1.5);
    let bar_rect = egui::Rect::from_min_size(
        Pos2::new(
            core_rect.left() + core_rect.width() * 0.13,
            core_rect.bottom() - core_rect.height() * 0.20 - bar_h * 0.5,
        ),
        Vec2::new(core_rect.width() * 0.44, bar_h),
    );
    painter.rect_filled(bar_rect, CornerRadius::same(1), Color32::WHITE);
}
