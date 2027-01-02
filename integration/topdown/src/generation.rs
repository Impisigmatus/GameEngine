use std::io;

use game_engine::NavigationGrid;

use crate::{
    chunks::CHUNK_SIZE,
    level::{ChestDefinition, Document, Level, PatrolPoint},
};

pub(crate) const GENERATOR_VERSION: u32 = 1;
const SIZE: u32 = 64;
const CENTER: u32 = CHUNK_SIZE / 2;

pub(crate) fn parse_seed(text: &str) -> Result<u64, &'static str> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("seed must be an unsigned decimal 64-bit integer");
    }
    text.parse()
        .map_err(|_| "seed must be an unsigned decimal 64-bit integer")
}

fn world_id(seed: u64) -> String {
    format!("generated-v{GENERATOR_VERSION}-{seed:016x}")
}

// Match Go's unsigned wrapping arithmetic. No shared random stream is used.
fn room_shape(seed: u64, column: u32, row: u32) -> u64 {
    let index = u64::from(row * (SIZE / CHUNK_SIZE) + column + 1);
    let value = seed.wrapping_add(index.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn generated_cell(shape: u64, column: u32, row: u32) -> char {
    if column == 0 || row == 0 || column == SIZE - 1 || row == SIZE - 1 {
        return '#';
    }
    let (x, y) = (column % CHUNK_SIZE, row % CHUNK_SIZE);
    if x == CENTER || y == CENTER {
        if (column == CENTER && (row == CENTER - 1 || row == CENTER + 1))
            || (row == CENTER && (column == CENTER - 1 || column == CENTER + 1))
        {
            return 'S';
        }
        return '.';
    }
    let extent = |shift: u32| 1 + ((shape >> shift) & 3) as u32 % 3;
    if x < CENTER - extent(0)
        || x > CENTER + extent(2)
        || y < CENTER - extent(4)
        || y > CENTER + extent(6)
    {
        return '#';
    }
    if (u64::from(x + 3 * y) + (shape >> 8)).is_multiple_of(5) {
        '~'
    } else {
        '.'
    }
}

pub(crate) fn generate_level(seed: u64) -> Result<Level, Box<dyn std::error::Error>> {
    let document = Document {
        version: 1,
        id: world_id(seed),
        rows: (0..SIZE)
            .map(|row| {
                (0..SIZE)
                    .map(|column| {
                        generated_cell(
                            room_shape(seed, column / CHUNK_SIZE, row / CHUNK_SIZE),
                            column,
                            row,
                        )
                    })
                    .collect()
            })
            .collect(),
        chests: (0..SIZE / CHUNK_SIZE)
            .flat_map(|row| {
                (0..SIZE / CHUNK_SIZE).map(move |column| {
                    let column = column * CHUNK_SIZE + CENTER;
                    let row = row * CHUNK_SIZE + CENTER;
                    ChestDefinition {
                        id: format!("chest-{column}-{row}"),
                        column,
                        row,
                    }
                })
            })
            .collect(),
        patrols: vec![vec![
            PatrolPoint { column: 6, row: 4 },
            PatrolPoint { column: 12, row: 4 },
        ]],
    };
    let level = Level::from_document(document)?;
    if !all_walkable_cells_connected(&level.navigation) {
        return Err(io::Error::other("generated world contains unreachable cells").into());
    }
    Ok(level)
}

fn all_walkable_cells_connected(grid: &NavigationGrid) -> bool {
    let start = grid.cell(CENTER as usize, CENTER as usize).unwrap();
    if !grid.is_walkable(start) {
        return false;
    }
    let mut visited = vec![false; (SIZE * SIZE) as usize];
    visited[start] = true;
    let mut queue = vec![start];
    let mut head = 0;
    while let Some(&cell) = queue.get(head) {
        head += 1;
        let (x, y) = grid.coordinates(cell).unwrap();
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            if let Some((x, y)) = x.checked_add_signed(dx).zip(y.checked_add_signed(dy))
                && let Some(next) = grid.cell(x, y)
                && grid.is_walkable(next)
                && !visited[next]
            {
                visited[next] = true;
                queue.push(next);
            }
        }
    }
    visited
        .into_iter()
        .enumerate()
        .all(|(cell, reached)| reached || !grid.is_walkable(cell))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde::Deserialize;

    use super::*;

    fn hash(bytes: impl IntoIterator<Item = u8>) -> String {
        let hash = bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
        });
        format!("{hash:016x}")
    }

    #[test]
    fn generation_matches_shared_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            seed: String,
            map_id: String,
            navigation: String,
            chunks_and_ids: String,
        }

        let fixtures: Vec<Fixture> = serde_json::from_slice(include_bytes!(
            "../../../examples/server/cmd/topdown/generation-cases.json"
        ))
        .unwrap();
        const SIDE: u32 = SIZE / CHUNK_SIZE;
        for fixture in fixtures {
            let seed = parse_seed(&fixture.seed).unwrap();
            let level = generate_level(seed).unwrap();
            assert_eq!(world_id(seed), fixture.map_id);
            assert!(all_walkable_cells_connected(&level.navigation));
            let navigation = (0..SIZE).flat_map(|row| {
                (0..SIZE).map(move |column| {
                    let shape = room_shape(seed, column / CHUNK_SIZE, row / CHUNK_SIZE);
                    match generated_cell(shape, column, row) {
                        '#' => 0,
                        '~' => 3,
                        _ => 1,
                    }
                })
            });
            assert_eq!(hash(navigation), fixture.navigation);
            let opened = BTreeSet::new();
            let chunks: Vec<_> = (0..SIDE * SIDE)
                .rev()
                .map(|index| level.chunk((index % SIDE, index / SIDE), &opened).unwrap())
                .collect();
            let mut bytes = Vec::new();
            for chunk in chunks.into_iter().rev() {
                assert_eq!(
                    chunk,
                    level.chunk((chunk.column, chunk.row), &opened).unwrap()
                );
                bytes.extend(chunk.cells);
                for chest in chunk.chests {
                    bytes.extend(chest.id.into_bytes());
                    bytes.push(0);
                }
            }
            assert_eq!(hash(bytes), fixture.chunks_and_ids);
            assert!(level.chunk((SIDE, 0), &opened).is_none());
        }
    }

    #[test]
    fn seed_requires_an_unsigned_decimal_integer() {
        for invalid in ["", "-1", "+1", "18446744073709551616", " 42", "0x2a"] {
            assert!(parse_seed(invalid).is_err(), "{invalid:?}");
        }
        assert_eq!(parse_seed("0"), Ok(0));
        assert_eq!(parse_seed("18446744073709551615"), Ok(u64::MAX));
    }
}
