use crate::scenario::{CELLS, EMPTY, Model, SIZE, WALL, mix};

pub struct Simulation {
    pub state: Vec<u32>,
    next: Vec<u32>,
}

impl Simulation {
    pub fn new(state: Vec<u32>) -> Self {
        Self {
            state,
            next: vec![0; CELLS],
        }
    }

    pub fn memory_bytes(&self) -> usize {
        (self.state.capacity() + self.next.capacity()) * size_of::<u32>()
    }

    pub fn step(&mut self, model: Model, seed: u32, tick: u32, flow: bool) {
        let offset = (tick as usize & 1, (tick as usize >> 1) & 1);
        for y in 0..SIZE / 2 {
            for x in 0..SIZE / 2 {
                let (x, y) = (2 * x + offset.0, 2 * y + offset.1);
                let right = (x + 1) % SIZE;
                let bottom = ((y + 1) % SIZE) * SIZE;
                let indices = [y * SIZE + x, y * SIZE + right, bottom + x, bottom + right];
                let block = indices.map(|i| self.state[i]);
                let updated = update(block, model, mix(seed ^ indices[0] as u32 ^ mix(tick)));
                for (index, value) in indices.into_iter().zip(updated) {
                    self.next[index] = if flow {
                        source_or_drain(index, value, tick)
                    } else {
                        value
                    };
                }
            }
        }
        std::mem::swap(&mut self.state, &mut self.next);
    }
}

// Keep the benchmark under sustained load after settling. The closed
// scenarios disable this boundary rule to check conservation.
fn source_or_drain(index: usize, state: u32, tick: u32) -> u32 {
    let (x, y) = (index % SIZE, index / SIZE);
    match y {
        2 if (16..SIZE - 16).contains(&x) && material(state) == EMPTY => {
            1 + (x as u32 / 16 + tick / 60) % 5
        }
        y if y == SIZE - 2 && material(state) != WALL => EMPTY,
        _ => state,
    }
}

pub fn material(state: u32) -> u32 {
    state & 7
}

// Vertical speed and subcell displacement use 1/16 of a cell.
fn accelerate(state: u32) -> u32 {
    let kind = material(state);
    if kind == EMPTY || kind == WALL {
        return state;
    }
    let gravity = [0, 8, 3, 10, 12, 4][kind as usize];
    let velocity = ((state >> 3 & 15) + gravity).min(15);
    let displacement = (state >> 7 & 15) + velocity;
    kind | velocity << 3 | displacement << 7
}

fn transfer(block: &mut [u32; 4], from: usize, to: usize, allowed: bool) -> bool {
    if allowed && material(block[to]) == EMPTY {
        block[to] = block[from] & 0x7ff;
        block[from] = EMPTY;
        true
    } else {
        false
    }
}

fn update(mut block: [u32; 4], model: Model, noise: u32) -> [u32; 4] {
    if !matches!(model, Model::Cells) {
        block = block.map(accelerate);
    }
    let eligible = [material(block[0]) != EMPTY, material(block[1]) != EMPTY];
    for column in [noise as usize & 1, (noise as usize & 1) ^ 1] {
        let state = block[column];
        let kind = material(state);
        if !eligible[column] || kind == WALL {
            continue;
        }
        let ready = matches!(model, Model::Cells) || state >> 7 >= 16;
        if transfer(&mut block, column, column + 2, ready) {
            continue;
        }
        let spread = [0, 15, 5, 12, 7, 4][kind as usize];
        let can_spread = (noise >> (4 + column * 4)) & 15 < spread;
        let open_corner =
            material(block[column + 2]) != WALL || material(block[column ^ 1]) != WALL;
        if transfer(
            &mut block,
            column,
            (column ^ 1) + 2,
            can_spread && open_corner && (ready || matches!(model, Model::Hybrid)),
        ) {
            continue;
        }
        if material(block[column + 2]) != EMPTY {
            let liquid = kind <= 2;
            if matches!(model, Model::Particles)
                || !liquid
                || !transfer(&mut block, column, column ^ 1, can_spread)
            {
                // A blocked particle loses its downward momentum.
                block[column] = kind;
            }
        }
    }
    for state in &mut block {
        if *state >> 7 >= 16 {
            *state = (*state & 127) | (15 << 7);
        }
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::{MODELS, scenario};

    #[test]
    fn seeded_models_preserve_mass_walls_and_replay() {
        let initial = scenario(19);
        let counts = |states: &[u32]| {
            let mut counts = [0; 7];
            for &state in states {
                counts[material(state) as usize] += 1;
            }
            counts
        };
        let mut outcomes = Vec::new();
        for model in MODELS {
            let mut first = Simulation::new(initial.clone());
            let mut replay = Simulation::new(initial.clone());
            for tick in 0..24 {
                first.step(model, 19, tick, false);
                replay.step(model, 19, tick, false);
            }
            assert_eq!(first.state, replay.state);
            assert_eq!(counts(&first.state), counts(&initial));
            assert_ne!(first.state, initial);
            for (&before, &after) in initial.iter().zip(&first.state) {
                assert_eq!(before == WALL, after == WALL);
            }
            outcomes.push(first.state);
        }
        assert_ne!(outcomes[0], outcomes[1]);
        assert_ne!(outcomes[1], outcomes[2]);
    }

    #[test]
    fn grains_fall_and_stop_at_walls() {
        for kind in 3..=5 {
            for model in MODELS {
                let mut free = [kind, WALL, EMPTY, WALL];
                let mut blocked = [kind, WALL, WALL, WALL];
                for _ in 0..12 {
                    free = update(free, model, 0);
                    blocked = update(blocked, model, 0);
                    if material(free[2]) == kind {
                        break;
                    }
                }
                assert_eq!(material(free[2]), kind);
                assert_eq!(blocked, [kind, WALL, WALL, WALL]);
                let corner = [kind, WALL, WALL, EMPTY];
                assert_eq!(update(corner, model, 0).map(material), corner);
            }
        }
    }

    #[test]
    fn open_workload_sources_and_drains() {
        let mut initial = vec![EMPTY; CELLS];
        initial[(SIZE - 2) * SIZE + 20] = 4;
        let mut simulation = Simulation::new(initial);
        simulation.step(Model::Cells, 19, 0, true);
        assert!(material(simulation.state[2 * SIZE + 20]) != EMPTY);
        assert_eq!(simulation.state[(SIZE - 2) * SIZE + 20], EMPTY);
    }

    #[test]
    fn liquids_differ_in_vertical_speed_and_lateral_spread() {
        assert_eq!(
            material(update([1, 0, WALL, WALL], Model::Cells, 10 << 4)[1]),
            1
        );
        assert_eq!(update([2, 0, WALL, WALL], Model::Cells, 10 << 4)[0], 2);
        let fast = update([1, 0, 0, 0], Model::Particles, 0);
        let slow = update([2, 0, 0, 0], Model::Particles, 0);
        assert_eq!(material(update(fast, Model::Particles, 0)[2]), 1);
        assert_eq!(material(update(slow, Model::Particles, 0)[0]), 2);
    }
}
