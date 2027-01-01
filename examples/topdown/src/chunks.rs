use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use game_engine::{Aabb2, TileLayer, Tilemap, Vec2};

use crate::{
    level::TILE,
    network::protocol::{Chest, Chunk, Welcome},
};

pub(crate) const CHUNK_SIZE: u32 = 8;
const LOADS_PER_FRAME: usize = 2;
pub(crate) const INTERACTION_RADIUS: f32 = 0.35;

pub(crate) type ChunkCoord = (u32, u32);

#[derive(Clone, Copy)]
pub(crate) struct MapLayout {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl MapLayout {
    pub(crate) fn new(width: u32, height: u32) -> io::Result<Self> {
        if !(3..=64).contains(&width) || !(3..=64).contains(&height) {
            return Err(invalid_map());
        }
        Ok(Self { width, height })
    }

    pub(crate) fn from_welcome(welcome: &Welcome) -> io::Result<Self> {
        if welcome.chunk_size != CHUNK_SIZE
            || welcome.map_version == 0
            || !valid_id(&welcome.map_id)
        {
            return Err(invalid_map());
        }
        Self::new(welcome.width, welcome.height)
    }

    pub(crate) fn origin(self) -> Vec2 {
        TILE * 0.5 * Vec2::new(-(self.width as f32), self.height as f32)
    }

    pub(crate) fn bounds(self) -> Aabb2 {
        let origin = self.origin();
        Aabb2::new(
            Vec2::new(origin.x, -origin.y),
            Vec2::new(-origin.x, origin.y),
        )
        .expect("validated map dimensions")
    }

    pub(crate) fn cell_center(self, column: u32, row: u32) -> Vec2 {
        self.top_left(column, row) + Vec2::new(TILE / 2.0, -TILE / 2.0)
    }

    pub(crate) fn cell_at(self, p: Vec2) -> Option<(u32, u32)> {
        let local = (p - self.origin()) * Vec2::new(1.0, -1.0) / TILE;
        if local.cmpge(Vec2::ZERO).all()
            && local
                .cmplt(Vec2::new(self.width as f32, self.height as f32))
                .all()
        {
            Some((local.x as u32, local.y as u32))
        } else {
            None
        }
    }

    pub(crate) fn chunk_at(self, p: Vec2) -> ChunkCoord {
        let local = (p - self.origin()) * Vec2::new(1.0, -1.0);
        (
            (local.x / TILE) as u32 / CHUNK_SIZE,
            (local.y / TILE) as u32 / CHUNK_SIZE,
        )
    }

    pub(crate) fn area(self, center: ChunkCoord) -> impl Iterator<Item = ChunkCoord> {
        let (x, y) = (center.0 as i32, center.1 as i32);
        [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
            .into_iter()
            .filter_map(move |(dx, dy)| {
                let coord = (u32::try_from(x + dx).ok()?, u32::try_from(y + dy).ok()?);
                self.contains(coord).then_some(coord)
            })
    }

    pub(crate) fn contains(self, (column, row): ChunkCoord) -> bool {
        column < self.width.div_ceil(CHUNK_SIZE) && row < self.height.div_ceil(CHUNK_SIZE)
    }

    fn top_left(self, column: u32, row: u32) -> Vec2 {
        self.origin() + TILE * Vec2::new(column as f32, -(row as f32))
    }

    pub(crate) fn cell_bounds(self, column: u32, row: u32) -> Aabb2 {
        let top_left = self.top_left(column, row);
        Aabb2::new(top_left - Vec2::Y * TILE, top_left + Vec2::X * TILE)
            .expect("map dimensions checked")
    }

    fn chunk_bounds(self, (column, row): ChunkCoord) -> Aabb2 {
        let top_left = self.top_left(column * CHUNK_SIZE, row * CHUNK_SIZE);
        let bottom_right = self.top_left(
            ((column + 1) * CHUNK_SIZE).min(self.width),
            ((row + 1) * CHUNK_SIZE).min(self.height),
        );
        Aabb2::new(
            Vec2::new(top_left.x, bottom_right.y),
            Vec2::new(bottom_right.x, top_left.y),
        )
        .expect("valid chunk bounds")
    }

    fn cells(self, chunk: &Chunk) -> impl Iterator<Item = (u32, u32, u8)> {
        chunk.cells.iter().enumerate().map(|(index, &cell)| {
            let index = index as u32;
            (
                chunk.column * CHUNK_SIZE + index % CHUNK_SIZE,
                chunk.row * CHUNK_SIZE + index / CHUNK_SIZE,
                cell,
            )
        })
    }

    pub(crate) fn validate_chunks(self, chunks: &[Chunk]) -> io::Result<()> {
        if chunks.len() > 5 {
            return Err(invalid_map());
        }
        let mut positions = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let mut chest_cells = BTreeSet::new();
        for chunk in chunks {
            if !self.contains((chunk.column, chunk.row))
                || !positions.insert((chunk.column, chunk.row))
                || chunk.cells.len() != (CHUNK_SIZE * CHUNK_SIZE) as usize
                || self.cells(chunk).any(|(x, y, tile)| {
                    if x < self.width && y < self.height {
                        !(1..=2).contains(&tile)
                    } else {
                        tile != 0
                    }
                })
                || chunk.chests.len() > chunk.cells.len()
            {
                return Err(invalid_map());
            }
            for chest in &chunk.chests {
                if !valid_id(&chest.id)
                    || !ids.insert(chest.id.as_str())
                    || !chest_cells.insert((chest.column, chest.row))
                    || !self.valid_chest(chunk, chest)
                {
                    return Err(invalid_map());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn valid_chest(self, chunk: &Chunk, chest: &Chest) -> bool {
        chest.column < self.width
            && chest.row < self.height
            && (chest.column / CHUNK_SIZE, chest.row / CHUNK_SIZE) == (chunk.column, chunk.row)
            && chunk.cells
                [((chest.row % CHUNK_SIZE) * CHUNK_SIZE + chest.column % CHUNK_SIZE) as usize]
                == 1
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn invalid_map() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid top-down chunks or map metadata",
    )
}

pub(crate) struct ChunkView {
    pub(crate) layout: MapLayout,
    desired: Vec<Chunk>,
    active: BTreeMap<ChunkCoord, LoadedChunk>,
    pub(crate) tilemap: Tilemap,
}

struct LoadedChunk {
    data: Chunk,
    walls: Vec<Aabb2>,
}

impl ChunkView {
    pub(crate) fn new(layout: MapLayout) -> Self {
        Self {
            layout,
            desired: Vec::new(),
            active: BTreeMap::new(),
            tilemap: Self::tilemap(layout, std::iter::empty()),
        }
    }

    pub(crate) fn request(&mut self, chunks: Vec<Chunk>) {
        self.desired = chunks;
    }

    pub(crate) fn advance(&mut self) -> bool {
        let previous_count = self.active.len();
        self.active.retain(|coord, _| {
            self.desired
                .iter()
                .any(|chunk| *coord == (chunk.column, chunk.row))
        });
        let mut redraw_tiles = self.active.len() != previous_count;
        let mut changed = redraw_tiles;
        let mut budget = LOADS_PER_FRAME;
        for data in &self.desired {
            let coord = (data.column, data.row);
            if let Some(active) = self.active.get_mut(&coord)
                && active.data.cells == data.cells
            {
                if active.data.chests != data.chests {
                    active.data.chests.clone_from(&data.chests);
                    changed = true;
                }
                continue;
            }
            if budget == 0 {
                continue;
            }
            budget -= 1;
            let walls = self
                .layout
                .cells(data)
                .filter(|&(_, _, tile)| tile == 2)
                .map(|(x, y, _)| self.layout.cell_bounds(x, y))
                .collect();
            self.active.insert(
                coord,
                LoadedChunk {
                    data: data.clone(),
                    walls,
                },
            );
            redraw_tiles = true;
            changed = true;
        }
        if redraw_tiles {
            self.tilemap =
                Self::tilemap(self.layout, self.active.values().map(|chunk| &chunk.data));
        }
        changed
    }

    pub(crate) fn active_cells(&self) -> impl Iterator<Item = (u32, u32, u8)> + '_ {
        self.active.values().flat_map(|chunk| {
            self.layout
                .cells(&chunk.data)
                .filter(|&(_, _, tile)| tile != 0)
        })
    }

    pub(crate) fn chests(&self) -> impl Iterator<Item = &Chest> {
        self.active.values().flat_map(|chunk| &chunk.data.chests)
    }

    pub(crate) fn is_active(&self, position: Vec2) -> bool {
        self.active.contains_key(&self.layout.chunk_at(position))
    }

    pub(crate) fn tile_at(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.layout.width || y >= self.layout.height {
            return None;
        }
        let chunk = self.active.get(&(x / CHUNK_SIZE, y / CHUNK_SIZE))?;
        chunk
            .data
            .cells
            .get(((y % CHUNK_SIZE) * CHUNK_SIZE + x % CHUNK_SIZE) as usize)
            .copied()
    }

    pub(crate) fn collision(&self, position: Vec2) -> Option<Vec<Aabb2>> {
        let (x, y) = self.layout.chunk_at(position);
        if !self.active.contains_key(&(x, y)) {
            return None;
        }
        let mut walls = Vec::new();
        for row in y.saturating_sub(1)..=y + 1 {
            for column in x.saturating_sub(1)..=x + 1 {
                let coord = (column, row);
                if let Some(chunk) = self.active.get(&coord) {
                    walls.extend_from_slice(&chunk.walls);
                } else if self.layout.contains(coord) {
                    walls.push(self.layout.chunk_bounds(coord));
                }
            }
        }
        Some(walls)
    }

    fn tilemap<'a>(layout: MapLayout, chunks: impl Iterator<Item = &'a Chunk>) -> Tilemap {
        let mut cells = vec![0; (layout.width * layout.height) as usize];
        for chunk in chunks {
            for (column, row, tile) in layout.cells(chunk) {
                if tile != 0 {
                    cells[(row * layout.width + column) as usize] = tile;
                }
            }
        }
        Tilemap::new(
            layout.origin(),
            Vec2::splat(TILE),
            layout.width,
            layout.height,
            2,
            vec![TileLayer { order: -1, cells }],
        )
        .expect("validated map chunks")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::{LOCAL_MAP, Level};

    #[test]
    fn loads_chunks_with_a_budget_and_unloads_them_without_resetting_world_state() {
        let level = Level::parse(LOCAL_MAP).unwrap();
        let mut view = ChunkView::new(level.layout);
        let mut opened = BTreeSet::new();
        opened.insert("west-lockbox".into());

        let left = level.layout.chunk_at(level.spawns[0]);
        view.request(level.area(left, &opened));
        assert!(view.advance());
        assert_eq!(view.active.len(), LOADS_PER_FRAME);
        assert!(
            view.chests()
                .any(|chest| chest.id == "west-lockbox" && chest.opened)
        );
        assert!(view.advance());
        assert!(view.active.len() > LOADS_PER_FRAME);

        view.request(level.area((2, 1), &opened));
        view.advance();
        assert!(!view.chests().any(|chest| chest.id == "west-lockbox"));
        view.request(level.area(left, &opened));
        view.advance();
        assert!(
            view.chests()
                .any(|chest| chest.id == "west-lockbox" && chest.opened)
        );
    }

    #[test]
    fn rejects_invalid_chunk_coordinates_tiles_and_chests() {
        let level = Level::parse(LOCAL_MAP).unwrap();
        let mut chunks = level.area((0, 0), &BTreeSet::new());
        assert!(level.layout.validate_chunks(&chunks).is_ok());
        chunks[0].cells[0] = 3;
        assert!(level.layout.validate_chunks(&chunks).is_err());
        chunks[0].cells[0] = 2;
        chunks[0].chests[0].row = 64;
        assert!(level.layout.validate_chunks(&chunks).is_err());
        chunks[0].chests[0].row = 6;
        chunks[0].column = u32::MAX;
        assert!(level.layout.validate_chunks(&chunks).is_err());
    }
}
