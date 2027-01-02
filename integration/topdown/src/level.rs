use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use game_engine::{NavigationGrid, Vec2};
use serde::Deserialize;

use crate::{
    chunks::{CHUNK_SIZE, ChunkCoord, MapLayout, valid_id},
    network::protocol::{Chest, Chunk},
};

pub(crate) const LOCAL_MAP: &[u8] =
    include_bytes!("../../../examples/server/cmd/topdown/level.json");
pub(crate) const TILE: f32 = 0.25;
pub(crate) const HALF_SIZE: f32 = 0.085;
pub(crate) const SPEED: f32 = 1.65;

#[derive(Deserialize)]
pub(crate) struct Document {
    pub(crate) version: u32,
    pub(crate) id: String,
    pub(crate) rows: Vec<String>,
    #[serde(default)]
    pub(crate) chests: Vec<ChestDefinition>,
    #[serde(default)]
    pub(crate) patrols: Vec<Vec<PatrolPoint>>,
}

#[derive(Deserialize)]
pub(crate) struct PatrolPoint {
    pub(crate) column: usize,
    pub(crate) row: usize,
}

#[derive(Deserialize)]
pub(crate) struct ChestDefinition {
    pub(crate) id: String,
    pub(crate) column: u32,
    pub(crate) row: u32,
}

pub(crate) struct Level {
    pub(crate) id: String,
    pub(crate) version: u32,
    pub(crate) layout: MapLayout,
    pub(crate) spawns: Vec<Vec2>,
    pub(crate) navigation: NavigationGrid,
    pub(crate) patrols: Vec<Vec<usize>>,
    chests: BTreeMap<ChunkCoord, Vec<Chest>>,
    #[cfg(test)]
    walls: Vec<game_engine::Aabb2>,
}

impl Level {
    pub(crate) fn has_chest(&self, id: &str) -> bool {
        self.chests.values().flatten().any(|chest| chest.id == id)
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        Self::from_document(serde_json::from_slice(data)?)
    }

    pub(crate) fn from_document(map: Document) -> Result<Self, Box<dyn std::error::Error>> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid top-down map");
        let (width, height) = (map.rows.first().map_or(0, String::len), map.rows.len());
        let layout = MapLayout::new(u32::try_from(width)?, u32::try_from(height)?)?;
        if map.version != 1 || !valid_id(&map.id) || map.rows.iter().any(|row| row.len() != width) {
            return Err(invalid().into());
        }

        let mut spawns = Vec::new();
        let mut costs = Vec::with_capacity(width * height);
        let mut chests = BTreeMap::<_, Vec<_>>::new();
        #[cfg(test)]
        let mut walls = Vec::new();
        for (row, line) in map.rows.iter().enumerate() {
            for (column, cell) in line.bytes().enumerate() {
                let (column, row) = (column as u32, row as u32);
                let cost = match cell {
                    b'#' => {
                        #[cfg(test)]
                        {
                            let center = layout.cell_center(column, row);
                            let half = Vec2::splat(TILE / 2.0);
                            walls.push(
                                game_engine::Aabb2::new(center - half, center + half).unwrap(),
                            );
                        }
                        0
                    }
                    b'S' => {
                        spawns.push(layout.cell_center(column, row));
                        1
                    }
                    b'.' => 1,
                    b'~' => 3,
                    _ => return Err(invalid().into()),
                };
                costs.push(cost);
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
            let (column, row) = (chest.column as usize, chest.row as usize);
            if !valid_id(&chest.id)
                || !ids.insert(chest.id.clone())
                || !chest_cells.insert((chest.column, chest.row))
                || column >= width
                || row >= height
                || costs[row * width + column] == 0
            {
                return Err(invalid().into());
            }
            chests.entry(coord).or_default().push(chest);
        }
        if spawns.is_empty() {
            return Err(invalid().into());
        }
        let navigation = NavigationGrid::new(width, height, costs).ok_or_else(invalid)?;
        if map.patrols.len() > 16 {
            return Err(invalid().into());
        }
        let patrols = map
            .patrols
            .into_iter()
            .map(|route| {
                if !(2..=16).contains(&route.len()) {
                    return Err(invalid());
                }
                route
                    .into_iter()
                    .map(|point| {
                        navigation
                            .cell(point.column, point.row)
                            .filter(|&cell| navigation.is_walkable(cell))
                            .ok_or_else(invalid)
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            id: map.id,
            version: map.version,
            layout,
            navigation,
            patrols,
            spawns,
            chests,
            #[cfg(test)]
            walls,
        })
    }

    // Build wire tiles on demand from the same walkability data used by A*.
    pub(crate) fn chunk(&self, coord: ChunkCoord, opened: &BTreeSet<String>) -> Option<Chunk> {
        if !self.layout.contains(coord) {
            return None;
        }
        let mut cells = vec![0; (CHUNK_SIZE * CHUNK_SIZE) as usize];
        for y in 0..CHUNK_SIZE {
            for x in 0..CHUNK_SIZE {
                let column = (coord.0 * CHUNK_SIZE + x) as usize;
                let row = (coord.1 * CHUNK_SIZE + y) as usize;
                if let Some(cell) = self.navigation.cell(column, row) {
                    cells[(y * CHUNK_SIZE + x) as usize] = if self.navigation.is_walkable(cell) {
                        1
                    } else {
                        2
                    };
                }
            }
        }
        let mut chests = self.chests.get(&coord).cloned().unwrap_or_default();
        for chest in &mut chests {
            chest.opened = opened.contains(&chest.id);
        }
        Some(Chunk {
            column: coord.0,
            row: coord.1,
            cells,
            chests,
        })
    }

    pub(crate) fn area(&self, center: ChunkCoord, opened: &BTreeSet<String>) -> Vec<Chunk> {
        self.layout
            .area(center)
            .filter_map(|coord| self.chunk(coord, opened))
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
            "../../../examples/server/cmd/topdown/movement-cases.json"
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

#[cfg(test)]
mod navigation_tests {
    use game_engine::{NavigationGrid, PathSearch, PathStatus};
    use serde::Deserialize;

    #[test]
    fn patrol_requires_both_coordinates() {
        let map = br#"{"version":1,"id":"patrol","rows":["S..","...","..."],"patrols":[[{"row":0},{"column":1,"row":1}]]}"#;
        assert!(super::Level::parse(map).is_err());
    }

    #[test]
    fn shared_paths_respect_costs_corners_chunks_and_budget() {
        #[derive(Deserialize)]
        struct Case {
            name: String,
            columns: usize,
            rows: Vec<String>,
            start: usize,
            goal: usize,
            blocked: Option<usize>,
            path: Vec<usize>,
        }
        let cases: Vec<Case> = serde_json::from_slice(include_bytes!(
            "../../../examples/server/cmd/topdown/navigation-cases.json"
        ))
        .unwrap();
        for case in cases {
            let costs = case
                .rows
                .iter()
                .flat_map(|row| row.bytes().map(|value| value - b'0'))
                .collect();
            let grid = NavigationGrid::new(case.columns, case.rows.len(), costs).unwrap();
            let mut search = PathSearch::new(&grid, case.start, case.goal, case.blocked);
            let result = (0..100)
                .find_map(|_| {
                    let mut budget = 1;
                    match search.advance(&grid, &mut budget) {
                        PathStatus::InProgress => {
                            assert_eq!(budget, 0);
                            None
                        }
                        PathStatus::Found(path) => Some(path),
                        PathStatus::Unreachable => Some(Vec::new()),
                    }
                })
                .expect("search completes within 100 queue pops");
            assert_eq!(result, case.path, "{}", case.name);
        }
    }
}

#[cfg(test)]
#[test]
fn decoder_topdown_level_cases() {
    let invalid = br#"{"version":1,"id":"bad","rows":["S..","..","..."]}"#;
    assert!(Level::parse(LOCAL_MAP).is_ok());
    assert!(Level::parse(invalid).is_err());
    crate::decoder_cases::exercise(&[LOCAL_MAP, invalid], 256 * 1024, |_, bytes| {
        if let Ok(level) = Level::parse(bytes) {
            assert!(!level.spawns.is_empty());
            for spawn in level.spawns {
                let (x, y) = level.layout.cell_at(spawn).unwrap();
                assert!(
                    level
                        .navigation
                        .is_walkable(level.navigation.cell(x as usize, y as usize).unwrap())
                );
            }
        }
    });
}
