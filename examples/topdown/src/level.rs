use std::io;

use game_engine::{Aabb2, TileLayer, Tilemap, Vec2};
use serde::Deserialize;

pub(crate) const LOCAL_MAP: &[u8] = include_bytes!("../../server/cmd/topdown/level.json");
pub(crate) const TILE: f32 = 0.25;
pub(crate) const HALF_SIZE: f32 = 0.085;
pub(crate) const SPEED: f32 = 1.65;

#[derive(Deserialize)]
struct Document {
    version: u32,
    rows: Vec<String>,
}

pub(crate) struct Level {
    pub(crate) tilemap: Tilemap,
    pub(crate) walls: Vec<Aabb2>,
    pub(crate) spawns: Vec<Vec2>,
    pub(crate) bounds: Aabb2,
}

impl Level {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, Box<dyn std::error::Error>> {
        let map: Document = serde_json::from_slice(data)?;
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid top-down map");
        let (width, height) = (map.rows.first().map_or(0, String::len), map.rows.len());
        if map.version != 1
            || !(3..=64).contains(&width)
            || !(3..=64).contains(&height)
            || map.rows.iter().any(|row| row.len() != width)
        {
            return Err(invalid().into());
        }

        let origin = TILE * 0.5 * Vec2::new(-(width as f32), height as f32);
        let mut walls = Vec::new();
        let mut spawns = Vec::new();
        let mut cells = Vec::with_capacity(width * height);
        for (row, line) in map.rows.iter().enumerate() {
            for (column, cell) in line.bytes().enumerate() {
                let top_left = origin + TILE * Vec2::new(column as f32, -(row as f32));
                match cell {
                    b'#' => {
                        walls.push(
                            Aabb2::new(
                                top_left - Vec2::new(0.0, TILE),
                                top_left + Vec2::new(TILE, 0.0),
                            )
                            .expect("map dimensions checked"),
                        );
                        cells.push(2);
                    }
                    b'S' | b'.' => {
                        if cell == b'S' {
                            spawns.push(top_left + Vec2::new(TILE / 2.0, -TILE / 2.0));
                        }
                        cells.push(1);
                    }
                    _ => return Err(invalid().into()),
                }
            }
        }
        if spawns.is_empty() {
            return Err(invalid().into());
        }
        let tilemap = Tilemap::new(
            origin,
            Vec2::splat(TILE),
            width as u32,
            height as u32,
            2,
            vec![TileLayer { order: -1, cells }],
        )?;
        let bounds = tilemap.bounds().expect("map dimensions checked");
        Ok(Self {
            tilemap,
            walls,
            spawns,
            bounds,
        })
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
                map.bounds,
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
            br####"{"version":1,"rows":["###","#S","###"]}"####.as_slice(),
            br####"{"version":1,"rows":["###","#.#","###"]}"####.as_slice(),
            br####"{"version":1,"rows":["###","#S#","##?"]}"####.as_slice(),
        ] {
            assert!(Level::parse(json).is_err());
        }
    }
}
