use game_engine::{MinimapArea, MinimapMarker, MinimapView, UiFrame, UiRect, Vec2};

use crate::chunks::ChunkView;

#[derive(Default)]
pub(crate) struct Minimap {
    areas: Vec<MinimapArea>,
    pub(crate) heading: Option<Vec2>,
}

impl Minimap {
    pub(crate) fn update(&mut self, chunks: &ChunkView) {
        self.areas.clear();
        self.areas
            .extend(chunks.active_cells().map(|(x, y, tile)| MinimapArea {
                bounds: chunks.layout.cell_bounds(x, y),
                color: if tile == 2 {
                    [0.12, 0.20, 0.32, 1.0]
                } else {
                    [0.07, 0.11, 0.15, 1.0]
                },
            }));
    }

    pub(crate) fn track(&mut self, delta: Vec2) {
        if let Some(heading) = delta.try_normalize() {
            self.heading = Some(heading);
        }
    }

    pub(crate) fn rect(&self, viewport: Vec2) -> Option<UiRect> {
        if self.areas.is_empty() || viewport.x < 320.0 || viewport.y < 240.0 {
            return None;
        }
        let size = Vec2::new(
            (viewport.x * 0.24).clamp(100.0, 212.0),
            (viewport.y * 0.26).clamp(75.0, 154.0),
        );
        Some(UiRect {
            position: Vec2::new(viewport.x - size.x - 18.0, 46.0),
            size,
        })
    }

    pub(crate) fn draw(
        &self,
        frame: &mut UiFrame<'_>,
        chunks: &ChunkView,
        viewport: Vec2,
        markers: impl Iterator<Item = MinimapMarker>,
    ) {
        let Some(rect) = self.rect(viewport) else {
            return;
        };
        let bounds = chunks.layout.bounds();
        let center = (bounds.min() + bounds.max()) * 0.5;
        let view = MinimapView::new(bounds, rect, center, 1.0).expect("positive finite layout");
        let visible: Vec<_> = markers
            .filter(|marker| {
                marker.position.cmpge(bounds.min()).all()
                    && marker.position.cmplt(bounds.max()).all()
                    && chunks.is_active(marker.position)
            })
            .collect();
        view.draw(frame, &self.areas, &visible);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chunks::{CHUNK_SIZE, MapLayout},
        network::protocol::Chunk,
    };

    #[test]
    fn background_and_markers_follow_loaded_chunks() {
        let layout = MapLayout::new(16, 8).unwrap();
        let mut chunks = ChunkView::new(layout);
        let chunk = |column| Chunk {
            column,
            row: 0,
            cells: vec![1; (CHUNK_SIZE * CHUNK_SIZE) as usize],
            chests: vec![],
        };
        let mut minimap = Minimap::default();
        for column in [0, 1] {
            chunks.request(vec![chunk(column)]);
            assert!(chunks.advance());
            minimap.update(&chunks);
            assert_eq!(minimap.areas.len(), 64);
            assert_eq!(
                minimap.areas[0].bounds,
                layout.cell_bounds(column * CHUNK_SIZE, 0)
            );
            let markers = [0, CHUNK_SIZE].into_iter().map(|x| MinimapMarker {
                position: layout.cell_center(x, 0),
                heading: None,
                size: 3.0,
                color: [1.0; 4],
                layer: 0,
            });
            let mut frame = UiFrame::default();
            minimap.draw(&mut frame, &chunks, Vec2::new(1000.0, 640.0), markers);
            assert_eq!(frame.items.len(), 66);
        }
        let mut frame = UiFrame::default();
        Minimap::default().draw(
            &mut frame,
            &ChunkView::new(layout),
            Vec2::splat(500.0),
            std::iter::empty(),
        );
        assert!(frame.items.is_empty());
    }
}
