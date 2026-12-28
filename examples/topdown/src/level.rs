use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use game_engine::Vec2;
use serde::Deserialize;

use crate::{
    chunks::{CHUNK_SIZE, ChunkCoord, MapLayout, valid_id},
    network::protocol::{Chest, Chunk},
};

pub(crate) const LOCAL_MAP: &[u8] = include_bytes!("../../server/cmd/topdown/level.json");
pub(crate) const TILE: f32 = 0.25;
pub(crate) const HALF_SIZE: f32 = 0.085;
pub(crate) const SPEED: f32 = 1.65;

#[derive(Deserialize)]
struct Document {
    version: u32,
    id: String,
    rows: Vec<String>,
    #[serde(default)]
    chests: Vec<ChestDefinition>,
}

#[derive(Deserialize)]
struct ChestDefinition {
    id: String,
    column: u32,
    row: u32,
}

pub(crate) struct Level {
    pub(crate) layout: MapLayout,
    pub(crate) spawns: Vec<Vec2>,
    chunks: BTreeMap<ChunkCoord, Chunk>,
    #[cfg(test)]
    walls: Vec<game_engine::Aabb2>,
}

impl Level {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        let map: Document = serde_json::from_slice(data)?;
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid top-down map");
        let (width, height) = (map.rows.first().map_or(0, String::len), map.rows.len());
        let layout = MapLayout::new(u32::try_from(width)?, u32::try_from(height)?)?;
        if map.version != 1 || !valid_id(&map.id) || map.rows.iter().any(|row| row.len() != width) {
            return Err(invalid().into());
        }

        let mut spawns = Vec::new();
        let mut chunks = BTreeMap::new();
        #[cfg(test)]
        let mut walls = Vec::new();
        for (row, line) in map.rows.iter().enumerate() {
            for (column, cell) in line.bytes().enumerate() {
                let (column, row) = (column as u32, row as u32);
                let coord = (column / CHUNK_SIZE, row / CHUNK_SIZE);
                let chunk = chunks.entry(coord).or_insert_with(|| Chunk {
                    column: coord.0,
                    row: coord.1,
                    cells: vec![0; (CHUNK_SIZE * CHUNK_SIZE) as usize],
                    chests: Vec::new(),
                });
                let index = ((row % CHUNK_SIZE) * CHUNK_SIZE + column % CHUNK_SIZE) as usize;
                chunk.cells[index] = match cell {
                    b'#' => {
                        #[cfg(test)]
                        {
                            let center = layout.cell_center(column, row);
                            let half = Vec2::splat(TILE / 2.0);
                            walls.push(
                                game_engine::Aabb2::new(center - half, center + half).unwrap(),
                            );
                        }
                        2
                    }
                    b'S' => {
                        spawns.push(layout.cell_center(column, row));
                        1
                    }
                    b'.' => 1,
                    _ => return Err(invalid().into()),
                };
            }
        }
        let mut ids = BTreeSet::new();
        let mut chest_cells = BTreeSet::new();
        for chest in map.chests {
            let chest = Chest {
                id: chest.id,
                column: chest.column,
                row: chest.row,
                opened: false,
            };
            let coord = (chest.column / CHUNK_SIZE, chest.row / CHUNK_SIZE);
            let chunk = chunks.get_mut(&coord).ok_or_else(invalid)?;
            if !valid_id(&chest.id)
                || !ids.insert(chest.id.clone())
                || !chest_cells.insert((chest.column, chest.row))
                || !layout.valid_chest(chunk, &chest)
            {
                return Err(invalid().into());
            }
            chunk.chests.push(chest);
        }
        if spawns.is_empty()
            || chunks
                .values()
                .any(|chunk| chunk.chests.len() > chunk.cells.len())
        {
            return Err(invalid().into());
        }
        Ok(Self {
            layout,
            spawns,
            chunks,
            #[cfg(test)]
            walls,
        })
    }

    pub(crate) fn area(&self, center: ChunkCoord, opened: &BTreeSet<String>) -> Vec<Chunk> {
        self.layout
            .area(center)
            .map(|coord| {
                let mut chunk = self.chunks[&coord].clone();
                for chest in &mut chunk.chests {
                    chest.opened = opened.contains(&chest.id);
                }
                chunk
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use game_engine::move_top_down;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        start: [f32; 2],
        end: [f32; 2],
        input: [f32; 2],
        milliseconds: u64,
    }

    #[test]
    fn movement_matches_shared_fixtures() {
        let map = Level::parse(LOCAL_MAP).unwrap();
        let cases: Vec<Case> = serde_json::from_slice(include_bytes!(
            "../../server/cmd/topdown/movement-cases.json"
        ))
        .unwrap();
        for case in cases {
            let actual = move_top_down(
                Vec2::from_array(case.start),
                Vec2::splat(HALF_SIZE),
                Vec2::from_array(case.input),
                SPEED,
                Duration::from_millis(case.milliseconds),
                map.layout.bounds(),
                &map.walls,
            );
            assert!(
                actual.abs_diff_eq(Vec2::from_array(case.end), 2e-5),
                "{}: {actual:?} != {:?}",
                case.name,
                case.end
            );
        }
    }

    #[test]
    fn map_rejects_bad_rows_and_missing_spawns() {
        for json in [
            br####"{"version":1,"id":"test","rows":["###","#S","###"]}"####.as_slice(),
            br####"{"version":1,"id":"test","rows":["###","#.#","###"]}"####.as_slice(),
            br####"{"version":1,"id":"test","rows":["###","#S#","##?"]}"####.as_slice(),
            br####"{"version":1,"id":"test","rows":["###","#S#","###"],"chests":[{"id":"a","column":1,"row":1},{"id":"b","column":1,"row":1}]}"####.as_slice(),
        ] {
            assert!(Level::parse(json).is_err());
        }
    }
}
