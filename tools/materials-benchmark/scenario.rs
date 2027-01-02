pub const SIZE: usize = 256;
pub const CELLS: usize = SIZE * SIZE;
pub const EMPTY: u32 = 0;
pub const WALL: u32 = 6;

#[derive(Clone, Copy, Debug)]
pub enum Model {
    Cells,
    Particles,
    Hybrid,
}

#[cfg(feature = "desktop")]
impl Model {
    pub fn id(self) -> u32 {
        self as u32
    }
}

pub const MODELS: [Model; 3] = [Model::Cells, Model::Particles, Model::Hybrid];

pub fn mix(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

pub fn scenario(seed: u32) -> Vec<u32> {
    (0..CELLS)
        .map(|index| {
            let (x, y) = (index % SIZE, index / SIZE);
            if x == 0
                || y == 0
                || x == SIZE - 1
                || y == SIZE - 1
                || (y % 42 == 25 && (x + y) % 64 < 40)
            {
                WALL
            } else if mix(seed ^ index as u32) % 10 < 6 {
                1 + mix(seed.wrapping_add(index as u32)) % 5
            } else {
                EMPTY
            }
        })
        .collect()
}
