use thiserror::Error;

use crate::{OrthographicCamera, PhysicalPosition, PhysicalSize, SpriteFrame, Vec2};

/// A layer of row-major cells. Cell zero is empty and other values index the tileset from one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileLayer {
    pub order: i32,
    pub cells: Vec<u8>,
}

/// A nonempty collection of rectangles in a tileset image.
#[derive(Clone, Debug)]
pub struct TileSet(Vec<SpriteFrame>);

impl TileSet {
    pub fn new(frames: Vec<SpriteFrame>) -> Result<Self, TilemapError> {
        if frames.is_empty()
            || frames.len() > usize::from(u8::MAX)
            || frames
                .iter()
                .any(|frame| frame.width == 0 || frame.height == 0)
        {
            return Err(TilemapError::InvalidTileset);
        }
        Ok(Self(frames))
    }

    pub(crate) fn frames(&self) -> &[SpriteFrame] {
        &self.0
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn frame(&self, cell: u8) -> Option<SpriteFrame> {
        self.0.get(usize::from(cell.checked_sub(1)?)).copied()
    }
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum TilemapError {
    #[error("invalid tileset frames")]
    InvalidTileset,
    #[error("invalid tilemap dimensions or origin")]
    InvalidGrid,
    #[error("tilemap layer has an invalid cell count or tile index")]
    InvalidLayer,
}

/// A rectangular world grid with a top-left origin and rows descending along world Y.
#[derive(Clone, Debug, PartialEq)]
pub struct Tilemap {
    origin: Vec2,
    tile_size: Vec2,
    columns: u32,
    rows: u32,
    tile_count: u8,
    layers: Vec<TileLayer>,
}

impl Tilemap {
    pub fn new(
        origin: Vec2,
        tile_size: Vec2,
        columns: u32,
        rows: u32,
        tile_count: u8,
        mut layers: Vec<TileLayer>,
    ) -> Result<Self, TilemapError> {
        let dimensions = Vec2::new(columns as f32, rows as f32);
        let end = origin + tile_size * dimensions * Vec2::new(1.0, -1.0);
        let len = columns.checked_mul(rows).ok_or(TilemapError::InvalidGrid)? as usize;
        if len == 0
            || !origin.is_finite()
            || !tile_size.is_finite()
            || tile_size.min_element() <= 0.0
            || !end.is_finite()
        {
            return Err(TilemapError::InvalidGrid);
        }
        if tile_count == 0
            || layers.iter().any(|layer| {
                layer.cells.len() != len || layer.cells.iter().any(|&cell| cell > tile_count)
            })
        {
            return Err(TilemapError::InvalidLayer);
        }
        layers.sort_by_key(|layer| layer.order);
        Ok(Self {
            origin,
            tile_size,
            columns,
            rows,
            tile_count,
            layers,
        })
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn matches(&self, tileset: &TileSet) -> bool {
        usize::from(self.tile_count) <= tileset.0.len()
    }

    /// Bounds of the entire map, including empty cells.
    pub fn bounds(&self) -> Option<crate::Aabb2> {
        let end =
            self.origin + self.tile_size * Vec2::new(self.columns as f32, -(self.rows as f32));
        crate::Aabb2::new(
            Vec2::new(self.origin.x, end.y),
            Vec2::new(end.x, self.origin.y),
        )
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        (self.columns, self.rows)
    }

    pub fn tile_size(&self) -> Vec2 {
        self.tile_size
    }

    /// Iterate over nonempty visible cells in layer and row-major order.
    /// Each item contains the layer, world center, and one-based tile index.
    pub fn visible(
        &self,
        camera: &OrthographicCamera,
        viewport: PhysicalSize<u32>,
    ) -> impl Iterator<Item = (i32, Vec2, u8)> + '_ {
        let top_left = camera.screen_to_world(PhysicalPosition::new(0.0, 0.0), viewport);
        let bottom_right = camera.screen_to_world(
            PhysicalPosition::new(f64::from(viewport.width), f64::from(viewport.height)),
            viewport,
        );
        let (columns, rows) = top_left
            .zip(bottom_right)
            .map_or((0..0, 0..0), |(top, bottom)| {
                let start = (top - self.origin) / self.tile_size * Vec2::new(1.0, -1.0);
                let end = (bottom - self.origin) / self.tile_size * Vec2::new(1.0, -1.0);
                let range = |a: f32, b: f32, limit| {
                    (a.floor() as u32).min(limit)..(b.ceil() as u32).min(limit)
                };
                (
                    range(start.x, end.x, self.columns),
                    range(start.y, end.y, self.rows),
                )
            });
        self.layers.iter().flat_map(move |layer| {
            let columns = columns.clone();
            rows.clone().flat_map(move |row| {
                columns.clone().filter_map(move |column| {
                    let tile = layer.cells[(row * self.columns + column) as usize];
                    let center = self.origin
                        + self.tile_size * Vec2::new(column as f32 + 0.5, -(row as f32 + 0.5));
                    (tile != 0).then_some((layer.order, center, tile))
                })
            })
        })
    }
}

/// A map and the uploaded sprite texture used to render its tiles.
#[derive(Clone, Copy)]
pub struct TilemapDraw<'a> {
    pub map: &'a Tilemap,
    pub tileset: &'a TileSet,
    pub texture: crate::AssetId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_tiles_include_partial_cells_and_respect_layer_order() {
        let map = Tilemap::new(
            Vec2::ZERO,
            Vec2::ONE,
            3,
            2,
            1,
            vec![
                TileLayer {
                    order: 4,
                    cells: vec![1; 6],
                },
                TileLayer {
                    order: -2,
                    cells: vec![1; 6],
                },
            ],
        )
        .unwrap();
        let camera = OrthographicCamera {
            position: Vec2::new(1.0, -0.5),
            height: 0.5,
        };
        let collect = |viewport| map.visible(&camera, viewport).collect::<Vec<_>>();
        let scene = collect(PhysicalSize::new(100, 100));
        assert_eq!(
            scene,
            [
                (-2, Vec2::new(0.5, -0.5), 1),
                (-2, Vec2::new(1.5, -0.5), 1),
                (4, Vec2::new(0.5, -0.5), 1),
                (4, Vec2::new(1.5, -0.5), 1),
            ]
        );
        assert_eq!(scene, collect(PhysicalSize::new(200, 200)));
        assert!(collect(PhysicalSize::new(0, 100)).is_empty());
    }
}
