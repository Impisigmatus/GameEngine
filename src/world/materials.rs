//! Deterministic, headless simulation of a cell-based material field.
mod save;

use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

pub const MATERIAL_CHUNK_SIZE: usize = 32;
pub const MATERIAL_SIDE: usize = 256;
const ACROSS: usize = MATERIAL_SIDE / MATERIAL_CHUNK_SIZE;
const CHUNKS: usize = ACROSS * ACROSS;
const CELLS: usize = MATERIAL_SIDE * MATERIAL_SIDE;
const BOUNDARY: u8 = 255;

#[derive(Debug, Error)]
pub enum MaterialError {
    #[error("{0}: {1}")]
    Document(String, String),
    #[error("invalid material cell or unloaded chunk")]
    Cell,
    #[error("invalid material chunk or incompatible chunk data")]
    Chunk,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Liquid,
    Granular,
    Solid,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: u8,
    kind: Kind,
    viscosity: u8,
    spread: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDocument {
    version: u32,
    revision: u32,
    materials: Vec<Rule>,
}

/// Validated v1 properties indexed by stable material IDs. Zero represents air.
#[derive(Clone)]
pub struct MaterialCatalog {
    revision: u32,
    rules: [Option<Rule>; 255],
}

impl MaterialCatalog {
    pub fn from_json(source: &Path, bytes: &[u8]) -> Result<Self, MaterialError> {
        let error = |message| MaterialError::Document(source.display().to_string(), message);
        let document: CatalogDocument =
            serde_json::from_slice(bytes).map_err(|err| error(err.to_string()))?;
        if document.version != 1 || document.revision == 0 || document.materials.is_empty() {
            return Err(error(
                "expected catalog version 1, nonzero revision and materials".into(),
            ));
        }
        let mut rules = [None; 255];
        for rule in document.materials {
            if rule.id == 0
                || rule.id == BOUNDARY
                || rule.viscosity > 15
                || rule.spread > 15
                || (rule.kind == Kind::Solid && (rule.viscosity != 0 || rule.spread != 0))
            {
                return Err(error(format!(
                    "invalid material properties for ID {}",
                    rule.id
                )));
            }
            if rules[rule.id as usize].replace(rule).is_some() {
                return Err(error(format!("duplicate material ID {}", rule.id)));
            }
        }
        Ok(Self {
            revision: document.revision,
            rules,
        })
    }

    pub fn revision(&self) -> u32 {
        self.revision
    }

    pub fn contains(&self, id: u8) -> bool {
        id == 0 || self.rule(id).is_some()
    }

    fn rule(&self, id: u8) -> Option<Rule> {
        self.rules.get(id as usize).copied().flatten()
    }

    fn solid(&self, id: u8) -> bool {
        id == BOUNDARY || self.rule(id).is_some_and(|rule| rule.kind == Kind::Solid)
    }
}

/// Zero-based coordinates of a 32×32 chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaterialChunk {
    pub x: usize,
    pub y: usize,
}

impl MaterialChunk {
    fn index(self) -> Option<usize> {
        (self.x < ACROSS && self.y < ACROSS).then(|| self.y * ACROSS + self.x)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MaterialStep {
    pub tick: u64,
    pub changed_cells: usize,
    pub awake_chunks: usize,
}

/// A 256×256 material field with fixed, closed outer edges.
pub struct MaterialGrid {
    catalog: MaterialCatalog,
    seed: u32,
    tick: u64,
    cells: Vec<u8>,
    chunks: [Option<u8>; CHUNKS],
}

impl MaterialGrid {
    pub fn new(catalog: MaterialCatalog, seed: u32) -> Self {
        Self {
            catalog,
            seed,
            tick: 0,
            cells: vec![0; CELLS],
            chunks: [Some(0); CHUNKS],
        }
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn cell(&self, x: usize, y: usize) -> Option<u8> {
        if x >= MATERIAL_SIDE || y >= MATERIAL_SIDE {
            return None;
        }
        self.chunks[chunk_at(x, y)].map(|_| self.cells[y * MATERIAL_SIDE + x])
    }

    pub fn set_cell(&mut self, x: usize, y: usize, id: u8) -> Result<(), MaterialError> {
        let old = self.cell(x, y).ok_or(MaterialError::Cell)?;
        if !inside(x, y) || !self.catalog.contains(id) {
            return Err(MaterialError::Cell);
        }
        if old != id {
            self.cells[y * MATERIAL_SIDE + x] = id;
            self.wake(chunk_at(x, y));
        }
        Ok(())
    }

    fn wake(&mut self, index: usize) {
        let (x, y) = (index % ACROSS, index / ACROSS);
        for row in y.saturating_sub(1)..=(y + 1).min(ACROSS - 1) {
            for column in x.saturating_sub(1)..=(x + 1).min(ACROSS - 1) {
                if let Some(quiet) = &mut self.chunks[row * ACROSS + column] {
                    *quiet = 0;
                }
            }
        }
    }

    pub fn step(&mut self) -> MaterialStep {
        self.tick = self.tick.wrapping_add(1);
        let (dx, dy) = (self.tick as usize & 1, (self.tick as usize >> 1) & 1);
        let mut dirty = [false; CHUNKS];
        let mut changed_cells = 0;
        for owner in 0..CHUNKS {
            let (left, top) = (
                owner % ACROSS * MATERIAL_CHUNK_SIZE,
                owner / ACROSS * MATERIAL_CHUNK_SIZE,
            );
            let quiet = self.chunks[owner];
            let crosses_loaded = |x, y| self.cell(x, y).is_some();
            let services_border = quiet.is_none()
                && ((dx == 1
                    && left + MATERIAL_CHUNK_SIZE < MATERIAL_SIDE
                    && crosses_loaded(left + MATERIAL_CHUNK_SIZE, top))
                    || (dy == 1
                        && top + MATERIAL_CHUNK_SIZE < MATERIAL_SIDE
                        && crosses_loaded(left, top + MATERIAL_CHUNK_SIZE)));
            if !matches!(quiet, Some(0..=3)) && !services_border {
                continue;
            }
            let mut possible = false;
            for y in (top + dy..top + MATERIAL_CHUNK_SIZE).step_by(2) {
                for x in (left + dx..left + MATERIAL_CHUNK_SIZE).step_by(2) {
                    if x + 1 == MATERIAL_SIDE || y + 1 == MATERIAL_SIDE {
                        continue;
                    }
                    if services_border
                        && x + 1 != left + MATERIAL_CHUNK_SIZE
                        && y + 1 != top + MATERIAL_CHUNK_SIZE
                    {
                        continue;
                    }
                    let positions = [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)];
                    let before = positions.map(|(x, y)| {
                        if inside(x, y) {
                            self.cell(x, y).unwrap_or(BOUNDARY)
                        } else {
                            BOUNDARY
                        }
                    });
                    let noise =
                        mix(self.seed ^ (y * MATERIAL_SIDE + x) as u32 ^ mix(self.tick as u32));
                    let after = update(&self.catalog, before, noise, false);
                    if before != after {
                        possible = true;
                        for (((x, y), old), new) in positions.into_iter().zip(before).zip(after) {
                            if old != new {
                                self.cells[y * MATERIAL_SIDE + x] = new;
                                dirty[chunk_at(x, y)] = true;
                                changed_cells += 1;
                            }
                        }
                    } else if !possible {
                        possible = update(&self.catalog, before, 0, true) != before
                            || update(&self.catalog, before, 1, true) != before;
                    }
                }
            }
            if let Some(quiet) = quiet {
                self.chunks[owner] = Some(if possible { 0 } else { quiet + 1 });
            }
        }
        for (index, changed) in dirty.into_iter().enumerate() {
            if changed {
                self.wake(index);
            }
        }
        MaterialStep {
            tick: self.tick,
            changed_cells,
            awake_chunks: self
                .chunks
                .iter()
                .filter(|quiet| matches!(quiet, Some(0..=3)))
                .count(),
        }
    }

    pub fn cells(&self) -> &[u8] {
        &self.cells
    }
}

fn inside(x: usize, y: usize) -> bool {
    x > 0 && y > 0 && x < MATERIAL_SIDE - 1 && y < MATERIAL_SIDE - 1
}

fn chunk_at(x: usize, y: usize) -> usize {
    y / MATERIAL_CHUNK_SIZE * ACROSS + x / MATERIAL_CHUNK_SIZE
}

fn mix(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

fn update(catalog: &MaterialCatalog, mut block: [u8; 4], noise: u32, optimistic: bool) -> [u8; 4] {
    let occupied = [block[0] != 0, block[1] != 0];
    let first = noise as usize & 1;
    for column in [first, first ^ 1] {
        if !occupied[column] {
            continue;
        }
        let Some(rule) = catalog.rule(block[column]) else {
            continue;
        };
        if rule.kind == Kind::Solid {
            continue;
        }
        let gravity = optimistic || (noise >> (16 + column * 4)) & 15 >= u32::from(rule.viscosity);
        let spread = rule.spread != 0
            && (optimistic || (noise >> (4 + column * 4)) & 15 < u32::from(rule.spread));
        let other = column ^ 1;
        if gravity && block[column + 2] == 0 {
            block.swap(column, column + 2);
        } else if gravity
            && spread
            && block[other + 2] == 0
            && (!catalog.solid(block[column + 2]) || !catalog.solid(block[other]))
        {
            block.swap(column, other + 2);
        } else if spread && rule.kind == Kind::Liquid && block[column + 2] != 0 && block[other] == 0
        {
            block.swap(column, other);
        }
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> MaterialGrid {
        MaterialGrid::new(
            MaterialCatalog::from_json(
                Path::new("catalog.json"),
                include_bytes!("../../integration/materials/resources/catalog.json"),
            )
            .unwrap(),
            19,
        )
    }

    #[test]
    fn replay_matches_shared_go_checkpoints() {
        #[derive(Deserialize)]
        struct Replay {
            seed: u32,
            edits: Vec<(u64, usize, usize, u8)>,
            checks: Vec<(u64, u32)>,
        }
        let replay: Replay = serde_json::from_slice(include_bytes!(
            "../../integration/proto/materials-replay.json"
        ))
        .unwrap();
        let mut world = grid();
        world.seed = replay.seed;
        for (tick, hash) in replay.checks {
            while world.tick() < tick {
                for &(edit_tick, x, y, id) in &replay.edits {
                    if edit_tick == world.tick() {
                        world.set_cell(x, y, id).unwrap();
                    }
                }
                world.step();
            }
            assert_eq!(crc32fast::hash(world.cells()), hash, "tick {tick}");
        }
    }

    #[test]
    fn sleep_matches_always_active_and_transfers_across_chunk_edges() {
        let mut sleeping = grid();
        let mut active = grid();
        for _ in 0..4 {
            sleeping.step();
        }
        assert_eq!(sleeping.step().awake_chunks, 0);
        for _ in 0..5 {
            active.step();
        }
        for (x, y, id) in [(31, 31, 3), (33, 30, 2), (32, 63, 1), (32, 70, 6)] {
            sleeping.set_cell(x, y, id).unwrap();
            active.set_cell(x, y, id).unwrap();
        }
        for _ in 0..80 {
            active.chunks.fill(Some(0));
            active.step();
            sleeping.step();
            assert_eq!(sleeping.cells(), active.cells());
        }
        assert!(sleeping.cells()[32 * MATERIAL_SIDE..].contains(&3));
        assert_eq!(sleeping.cells().iter().filter(|&&id| id != 0).count(), 4);
    }

    #[test]
    fn unloading_and_checkpoints_keep_cells_and_tick() {
        let mut original = grid();
        let chunk = MaterialChunk { x: 1, y: 1 };
        original.set_cell(33, 33, 6).unwrap();
        original.step();
        let diff = original.save_chunk(chunk, 1).unwrap();
        original.unload_chunk(chunk).unwrap();
        assert_eq!(original.cell(33, 33), None);
        assert!(original.load_chunk(chunk, 2, &diff).is_err());
        original.load_chunk(chunk, 1, &diff).unwrap();
        assert_eq!(original.cell(33, 33), Some(6));
        let chunks: Vec<_> = (0..CHUNKS)
            .map(|index| {
                let chunk = MaterialChunk {
                    x: index % ACROSS,
                    y: index / ACROSS,
                };
                (chunk, original.save_chunk(chunk, 1).unwrap())
            })
            .collect();
        let mut restored = grid();
        restored.restore_checkpoint(1, &chunks).unwrap();
        assert_eq!(restored.tick(), original.tick());
        assert_eq!(restored.cells(), original.cells());
        restored.step();
        original.step();
        assert_eq!(restored.cells(), original.cells());
    }
}
