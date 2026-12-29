use crate::{Aabb2, UiFrame, UiItem, UiPanel, UiRect, Vec2};

/// A colored region in world coordinates.
#[derive(Clone, Copy, Debug)]
pub struct MinimapArea {
    pub bounds: Aabb2,
    pub color: [f32; 4],
}

/// An object on the map. Marker sizes are expressed in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct MinimapMarker {
    pub position: Vec2,
    pub heading: Option<Vec2>,
    pub size: f32,
    pub layer: i32,
    pub color: [f32; 4],
}

/// Projects world coordinates into a clipped HUD rectangle.
pub struct MinimapView {
    viewport: UiRect,
    world_center: Vec2,
    scale: f32,
}

impl MinimapView {
    /// At zoom 1, centering on the world bounds fits the entire world.
    pub fn new(bounds: Aabb2, viewport: UiRect, center: Vec2, zoom: f32) -> Option<Self> {
        let scale = (viewport.size / (bounds.max() - bounds.min())).min_element() * zoom;
        (viewport.is_visible() && center.is_finite() && scale.is_finite() && scale > 0.0).then_some(
            Self {
                viewport,
                world_center: center,
                scale,
            },
        )
    }

    /// Convert a world position to logical pixels, including points outside the view.
    pub fn world_to_ui(&self, position: Vec2) -> Option<Vec2> {
        let point = self.viewport.position
            + self.viewport.size * 0.5
            + (position - self.world_center) * Vec2::new(self.scale, -self.scale);
        point.is_finite().then_some(point)
    }

    /// Append the background, regions and markers in drawing order.
    pub fn draw(&self, frame: &mut UiFrame<'_>, areas: &[MinimapArea], markers: &[MinimapMarker]) {
        self.panel(
            frame,
            self.viewport.position,
            self.viewport.position + self.viewport.size,
            [0.012, 0.022, 0.035, 0.95],
        );
        for area in areas {
            if let (Some(a), Some(b)) = (
                self.world_to_ui(area.bounds.min()),
                self.world_to_ui(area.bounds.max()),
            ) {
                self.panel(frame, a.min(b), a.max(b), area.color);
            }
        }
        let mut ordered: Vec<_> = markers.iter().collect();
        ordered.sort_by_key(|marker| marker.layer);
        for marker in ordered {
            let Some(point) = self.world_to_ui(marker.position) else {
                continue;
            };
            let half = Vec2::splat(marker.size * 0.5);
            self.panel(frame, point - half, point + half, marker.color);
            if let Some(heading) = marker.heading.and_then(Vec2::try_normalize) {
                let direction = heading * Vec2::new(1.0, -1.0);
                for distance in [0.65, 1.0] {
                    let tip = point + direction * marker.size * distance;
                    let radius = half * (1.0 - distance * 0.5);
                    self.panel(frame, tip - radius, tip + radius, marker.color);
                }
            }
        }
    }

    fn panel(&self, frame: &mut UiFrame<'_>, min: Vec2, max: Vec2, color: [f32; 4]) {
        if !min.is_finite() || !max.is_finite() || !color.iter().all(|v| v.is_finite()) {
            return;
        }
        let min = min.max(self.viewport.position);
        let max = max.min(self.viewport.position + self.viewport.size);
        let rect = UiRect {
            position: min,
            size: max - min,
        };
        if rect.is_visible() {
            frame.items.push(UiItem::Panel(UiPanel { rect, color }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_world_aspect_and_flips_y() {
        let bounds = Aabb2::new(Vec2::new(-2.0, -1.0), Vec2::new(2.0, 1.0)).unwrap();
        let viewport = UiRect {
            position: Vec2::new(10.0, 20.0),
            size: Vec2::splat(100.0),
        };
        let view = MinimapView::new(bounds, viewport, Vec2::ZERO, 1.0).unwrap();
        assert_eq!(view.world_to_ui(bounds.min()), Some(Vec2::new(10.0, 95.0)));
        assert_eq!(view.world_to_ui(bounds.max()), Some(Vec2::new(110.0, 45.0)));
        let zoomed = MinimapView::new(bounds, viewport, Vec2::X, 2.0).unwrap();
        assert_eq!(zoomed.world_to_ui(Vec2::X), Some(Vec2::new(60.0, 70.0)));
        assert_eq!(zoomed.world_to_ui(Vec2::NAN), None);
        assert!(MinimapView::new(bounds, viewport, Vec2::ZERO, 0.0).is_none());
    }

    #[test]
    fn clips_static_regions_and_projects_heading() {
        let bounds = Aabb2::new(-Vec2::ONE, Vec2::ONE).unwrap();
        let viewport = UiRect {
            position: Vec2::ZERO,
            size: Vec2::new(200.0, 100.0),
        };
        let view = MinimapView::new(bounds, viewport, Vec2::ZERO, 2.0).unwrap();
        let color = [0.2; 4];
        let areas = [
            MinimapArea { bounds, color },
            MinimapArea {
                bounds: Aabb2::new(Vec2::splat(2.0), Vec2::splat(3.0)).unwrap(),
                color,
            },
        ];
        let markers = [MinimapMarker {
            position: Vec2::ZERO,
            heading: Some(Vec2::Y),
            size: 10.0,
            layer: 0,
            color,
        }];
        let mut frame = UiFrame::default();
        view.draw(&mut frame, &areas, &markers);
        assert_eq!(frame.items.len(), 5);
        let UiItem::Panel(area) = frame.items[1] else {
            panic!("expected area")
        };
        assert_eq!(area.rect.position, viewport.position);
        assert_eq!(area.rect.size, viewport.size);
        let UiItem::Panel(tip) = frame.items[4] else {
            panic!("expected heading")
        };
        assert_eq!(
            tip.rect.position + tip.rect.size * 0.5,
            Vec2::new(100.0, 40.0)
        );
    }

    #[test]
    fn clips_panels_and_orders_marker_layers() {
        let bounds = Aabb2::new(-Vec2::ONE, Vec2::ONE).unwrap();
        let viewport = UiRect {
            position: Vec2::ZERO,
            size: Vec2::splat(100.0),
        };
        let view = MinimapView::new(bounds, viewport, Vec2::ZERO, 1.0).unwrap();
        let marker = MinimapMarker {
            position: Vec2::X,
            heading: Some(Vec2::X),
            size: 10.0,
            layer: 1,
            color: [1.0; 4],
        };
        let mut frame = UiFrame::default();
        view.draw(
            &mut frame,
            &[],
            &[
                marker,
                MinimapMarker {
                    layer: 0,
                    color: [0.5; 4],
                    ..marker
                },
                MinimapMarker {
                    position: Vec2::splat(10.0),
                    ..marker
                },
            ],
        );
        assert_eq!(frame.items.len(), 3);
        let UiItem::Panel(first) = frame.items[1] else {
            panic!("expected panel")
        };
        assert_eq!(first.rect.position, Vec2::new(95.0, 45.0));
        assert_eq!(first.rect.size, Vec2::new(5.0, 10.0));
        assert_eq!(first.color, [0.5; 4]);
    }
}
