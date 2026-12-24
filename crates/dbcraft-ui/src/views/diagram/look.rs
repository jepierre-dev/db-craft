use dbcraft_diagram::{Point, Rect};
use egui::{Color32, Pos2};

use crate::state::Camera;
use crate::theme::Palette;

/// How much of each table is worth drawing at the current zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Detail {
    Names,
    Columns,
    Types,
}

impl Detail {
    pub fn at(zoom: f32) -> Self {
        // Below these the text would be under 7 points: noise that costs time to draw.
        match zoom {
            z if z >= 0.66 => Self::Types,
            z if z >= 0.54 => Self::Columns,
            _ => Self::Names,
        }
    }
}

/// Everything needed to turn the diagram into pixels in this frame.
pub struct Look<'a> {
    pub p: &'a Palette,
    pub camera: Camera,
    /// Corner of the canvas on the screen.
    pub corner: Pos2,
    pub detail: Detail,
}

impl<'a> Look<'a> {
    pub fn new(p: &'a Palette, camera: Camera, corner: Pos2) -> Self {
        Self {
            p,
            camera,
            corner,
            detail: Detail::at(camera.zoom),
        }
    }

    pub fn pos(&self, point: Point) -> Pos2 {
        let (origin, zoom) = (self.camera.origin, self.camera.zoom);
        Pos2::new(
            self.corner.x + (point.x - origin.x) * zoom,
            self.corner.y + (point.y - origin.y) * zoom,
        )
    }

    pub fn rect(&self, rect: &Rect) -> egui::Rect {
        egui::Rect::from_min_max(self.pos(rect.min), self.pos(rect.max))
    }

    pub fn size(&self, length: f32) -> f32 {
        length * self.camera.zoom
    }

    /// Font size in steps of half a point: every new size draws all its letters again.
    pub fn font_size(&self, size: f32) -> f32 {
        half_points(self.size(size))
    }

    /// Fades what has nothing to do with the selected table. It stays opaque, or lines would
    /// show through the cards.
    pub fn faded(&self, color: Color32, faded: bool) -> Color32 {
        if faded {
            color.lerp_to_gamma(self.p.bg_canvas, 0.72)
        } else {
            color
        }
    }

    /// Fainter from far away, where lines are as thick as from close up but tables are tiny.
    pub fn line_color(&self) -> Color32 {
        let far = (1.0 - self.camera.zoom / 0.4).clamp(0.0, 1.0);
        let canvas = self.p.bg_canvas;
        self.p.text_muted.lerp_to_gamma(canvas, 0.35 + 0.4 * far)
    }
}

/// Rounds down, so the text is never wider than the space computed for it.
pub fn half_points(size: f32) -> f32 {
    (size * 2.0).floor() * 0.5
}
