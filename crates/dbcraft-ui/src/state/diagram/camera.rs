use dbcraft_diagram::{Point, Rect};

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 3.0;
pub(super) const FIT_MARGIN: f32 = 28.0;
const FLIGHT_SECONDS: f64 = 0.22;

/// Part of the diagram in view. Screen positions are relative to the corner of the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Diagram point at the top left corner.
    pub origin: Point,
    pub zoom: f32,
}

impl Camera {
    pub fn to_world(self, screen: Point) -> Point {
        Point::new(
            self.origin.x + screen.x / self.zoom,
            self.origin.y + screen.y / self.zoom,
        )
    }

    pub fn visible(self, size: Point) -> Rect {
        Rect::from_corners(self.origin, self.to_world(size))
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.origin.x -= dx / self.zoom;
        self.origin.y -= dy / self.zoom;
    }

    /// The diagram point under `anchor` stays under it.
    pub fn zoom_at(&mut self, anchor: Point, factor: f32) {
        let fixed = self.to_world(anchor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.origin = Point::new(
            fixed.x - anchor.x / self.zoom,
            fixed.y - anchor.y / self.zoom,
        );
    }

    pub fn centered(center: Point, zoom: f32, size: Point) -> Self {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let origin = Point::new(
            center.x - size.x * 0.5 / zoom,
            center.y - size.y * 0.5 / zoom,
        );
        Self { origin, zoom }
    }

    /// Everything in view, never enlarged beyond its real size.
    pub fn fitting(bounds: Rect, size: Point) -> Self {
        let room = |total: f32| (total - FIT_MARGIN * 2.0).max(1.0);
        let zoom = (room(size.x) / bounds.width().max(1.0))
            .min(room(size.y) / bounds.height().max(1.0))
            .min(1.0);
        Self::centered(bounds.center(), zoom, size)
    }
}

/// Short trip of the camera, so that jumping to a table does not disorient.
#[derive(Clone, Copy, Debug)]
pub(super) struct Flight {
    pub from: Camera,
    pub to: Camera,
    pub start: f64,
}

impl Flight {
    /// Where the camera is, or `None` once it has arrived.
    pub fn at(&self, now: f64, size: Point) -> Option<Camera> {
        let t = ((now - self.start) / FLIGHT_SECONDS).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            return None;
        }
        let eased = 1.0 - (1.0 - t).powi(3);
        let mix = |a: f32, b: f32| a + (b - a) * eased;
        let (from, to) = (self.from, self.to);
        let (a, b) = (from.visible(size).center(), to.visible(size).center());
        let center = Point::new(mix(a.x, b.x), mix(a.y, b.y));
        // Zoom is a ratio: halfway between 0.1 and 1 is 0.3, not 0.55.
        let zoom = mix(from.zoom.ln(), to.zoom.ln()).exp();
        Some(Camera::centered(center, zoom, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Point = Point::new(1_000.0, 700.0);

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut camera = Camera {
            origin: Point::new(-120.0, 45.0),
            zoom: 0.8,
        };
        let cursor = Point::new(333.0, 222.0);
        let before = camera.to_world(cursor);
        for factor in [1.3, 0.4, 100.0, 0.0001] {
            camera.zoom_at(cursor, factor);
            assert!((MIN_ZOOM..=MAX_ZOOM).contains(&camera.zoom));
            assert!(close(before, camera.to_world(cursor)), "{camera:?}");
        }
    }

    #[test]
    fn fitting_shows_everything_without_enlarging() {
        let bounds = Rect::new(-500.0, 100.0, 4_000.0, 900.0);
        let seen = Camera::fitting(bounds, SIZE).visible(SIZE);
        assert!(seen.contains(bounds.min) && seen.contains(bounds.max));
        let small = Rect::new(0.0, 0.0, 50.0, 50.0);
        assert_eq!(Camera::fitting(small, SIZE).zoom, 1.0);
        assert!(Camera::fitting(Rect::default(), Point::default())
            .zoom
            .is_finite());
    }
}
