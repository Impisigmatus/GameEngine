use crate::{AssetId, InputState, TextRun, UiPanel, UiRect, UnicodeTextRun, Vec2};

/// Axis used by a stack of equal-sized logical-pixel cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiAxis {
    Horizontal,
    #[default]
    Vertical,
}

/// Equal-sized cells with padding and gaps. Invalid or collapsed cells are absent.
#[derive(Clone, Copy, Debug)]
pub struct UiContainer {
    pub rect: UiRect,
    pub axis: UiAxis,
    pub padding: f32,
    pub gap: f32,
    pub cells: u32,
}

impl UiContainer {
    pub fn cell(self, index: u32) -> Option<UiRect> {
        if index >= self.cells
            || !self.rect.is_visible()
            || !self.padding.is_finite()
            || self.padding < 0.0
            || !self.gap.is_finite()
            || self.gap < 0.0
        {
            return None;
        }
        let mut size = self.rect.size - Vec2::splat(2.0 * self.padding);
        let axis = usize::from(self.axis == UiAxis::Vertical);
        size[axis] = (size[axis] - self.gap * (self.cells - 1) as f32) / self.cells as f32;
        let mut position = self.rect.position + Vec2::splat(self.padding);
        position[axis] += index as f32 * (size[axis] + self.gap);
        let rect = UiRect { position, size };
        rect.is_visible().then_some(rect)
    }
}

/// Vertical scroll position in logical pixels.
#[derive(Clone, Copy, Debug, Default)]
pub struct UiScrollState {
    offset: f32,
}

impl UiScrollState {
    pub fn offset(self) -> f32 {
        self.offset
    }

    /// Keep the offset within the current content, then scroll while the pointer
    /// is over the viewport. Returns whether this area consumed wheel movement.
    pub fn update(&mut self, input: &InputState, viewport: UiRect, content_height: f32) -> bool {
        let over = input
            .cursor_position_logical()
            .is_some_and(|point| viewport.contains(Vec2::new(point.x as f32, point.y as f32)));
        let delta = if over && input.is_focused() && !input.lost_focus_this_frame() {
            input.wheel_delta_logical().y
        } else {
            0.0
        };
        self.set_offset(self.offset - delta, viewport, content_height);
        delta.is_finite() && delta != 0.0 && max_offset(viewport, content_height) > 0.0
    }

    pub fn set_offset(&mut self, offset: f32, viewport: UiRect, content_height: f32) {
        if offset.is_finite() {
            self.offset = offset.clamp(0.0, max_offset(viewport, content_height));
        }
    }

    /// Move a content-space rectangle into its scrolled position. Apply the
    /// same viewport clip when drawing it and registering its hit area.
    pub fn content(self, mut rect: UiRect) -> UiRect {
        rect.position.y -= self.offset;
        rect
    }

    /// Scrollbar thumb within a caller-supplied track, if scrolling is possible.
    pub fn thumb(self, track: UiRect, viewport: UiRect, content_height: f32) -> Option<UiRect> {
        let max = max_offset(viewport, content_height);
        if !track.is_visible() || max <= 0.0 {
            return None;
        }
        let height = (track.size.y * (viewport.size.y / content_height))
            .max(8.0)
            .min(track.size.y);
        let progress = self.offset.clamp(0.0, max) / max;
        Some(UiRect {
            position: track.position + Vec2::Y * (track.size.y - height) * progress,
            size: Vec2::new(track.size.x, height),
        })
    }
}

fn max_offset(viewport: UiRect, content_height: f32) -> f32 {
    if viewport.is_visible() && content_height.is_finite() {
        (content_height - viewport.size.y).max(0.0)
    } else {
        0.0
    }
}

/// Draw commands in insertion order. Clips are in logical window coordinates.
#[derive(Default)]
pub struct UiDrawList<'a> {
    pub items: Vec<UiDrawEntry<'a>>,
}

impl<'a> UiDrawList<'a> {
    pub fn push(&mut self, item: UiDrawItem<'a>, clip: Option<UiRect>) {
        self.items.push(UiDrawEntry { item, clip });
    }
}

#[derive(Clone, Copy, Debug)]
pub struct UiDrawEntry<'a> {
    pub clip: Option<UiRect>,
    pub item: UiDrawItem<'a>,
}

#[derive(Clone, Copy, Debug)]
pub enum UiDrawItem<'a> {
    Panel(UiPanel),
    Text(TextRun<'a>),
    Unicode(UnicodeTextRun<'a>),
    NineSlice(UiNineSlice),
}

/// A texture stretched as nine separate pieces. Edges are left, top, right,
/// bottom. Source edges are fractions of the source dimensions, destination
/// edges are logical pixels. Small destinations proportionally shrink borders.
#[derive(Clone, Copy, Debug)]
pub struct UiNineSlice {
    pub rect: UiRect,
    pub texture: AssetId,
    pub source_edges: [f32; 4],
    pub edges: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct UiSliceQuad {
    pub rect: UiRect,
    /// Top-left and bottom-right normalized source coordinates.
    pub uv: [[f32; 2]; 2],
}

impl UiNineSlice {
    pub fn parts(self) -> Vec<UiSliceQuad> {
        let [left, top, right, bottom] = self.edges;
        let [u_left, v_top, u_right, v_bottom] = self.source_edges;
        if !self.rect.is_visible()
            || self
                .edges
                .into_iter()
                .any(|edge| !edge.is_finite() || edge < 0.0)
            || self
                .source_edges
                .into_iter()
                .any(|edge| !(0.0..=1.0).contains(&edge))
            || u_left + u_right > 1.0
            || v_top + v_bottom > 1.0
        {
            return Vec::new();
        }
        let cuts = |position: f32, size: f32, before: f32, after: f32| {
            let border = f64::from(before) + f64::from(after);
            if border >= f64::from(size) {
                let center = position + (f64::from(size) * (f64::from(before) / border)) as f32;
                [position, center, center, position + size]
            } else {
                [
                    position,
                    position + before,
                    position + size - after,
                    position + size,
                ]
            }
        };
        let xs = cuts(self.rect.position.x, self.rect.size.x, left, right);
        let ys = cuts(self.rect.position.y, self.rect.size.y, top, bottom);
        let us = [0.0, u_left, 1.0 - u_right, 1.0];
        let vs = [0.0, v_top, 1.0 - v_bottom, 1.0];
        let mut parts = Vec::with_capacity(9);
        for row in 0..3 {
            for col in 0..3 {
                let rect = UiRect {
                    position: Vec2::new(xs[col], ys[row]),
                    size: Vec2::new(xs[col + 1] - xs[col], ys[row + 1] - ys[row]),
                };
                if rect.is_visible() {
                    parts.push(UiSliceQuad {
                        rect,
                        uv: [[us[col], vs[row]], [us[col + 1], vs[row + 1]]],
                    });
                }
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_nine_slice_preserves_border_proportions() {
        let mut assets =
            crate::AssetStore::new(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        let texture = assets.load("Cargo.toml").unwrap();
        let slice = UiNineSlice {
            rect: UiRect {
                position: Vec2::ZERO,
                size: Vec2::new(4.0, 30.0),
            },
            texture,
            source_edges: [0.2; 4],
            edges: [8.0, 4.0, 8.0, 4.0],
        };
        let pieces = slice.parts();
        assert_eq!(pieces.len(), 6);
        assert_eq!(pieces[0].rect.size, Vec2::new(2.0, 4.0));
        assert_eq!(pieces[1].rect.position.x, 2.0);
        assert_eq!(pieces[1].uv, [[0.8, 0.0], [1.0, 0.2]]);
    }

    #[test]
    fn scroll_offset_clamps_after_resize() {
        let mut state = UiScrollState::default();
        let mut viewport = UiRect {
            position: Vec2::ZERO,
            size: Vec2::splat(30.0),
        };
        state.set_offset(50.0, viewport, 70.0);
        assert_eq!(state.offset(), 40.0);
        viewport.size.y = 80.0;
        state.set_offset(state.offset(), viewport, 70.0);
        assert_eq!(state.offset(), 0.0);
    }
}
