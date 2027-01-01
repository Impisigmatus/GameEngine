use crate::{
    scenario::{CELLS, SIZE, WALL},
    simulation::material,
};
use game_engine::MAX_MESSAGE_SIZE;

const CHUNK: usize = 32;
const CHUNK_COUNT: usize = (SIZE / CHUNK).pow(2);
const HEADER: usize = 10;
const EMPTY_DELTA: u8 = 255;
pub const FULL: u32 = u32::MAX;

fn index(chunk: usize, cell: usize) -> usize {
    let chunks_per_row = SIZE / CHUNK;
    let x = chunk % chunks_per_row * CHUNK + cell % CHUNK;
    let y = chunk / chunks_per_row * CHUNK + cell / CHUNK;
    y * SIZE + x
}

// A full chunk is dense. A delta lists changed local offsets and values,
// switching to dense form when that is smaller.
pub fn encode(base: Option<&[u8]>, state: &[u32], tick: u32, base_tick: u32, out: &mut Vec<u8>) {
    out.clear();
    let mut frame_offsets = [0; CHUNK_COUNT];
    let mut frame_count = 0;
    for chunk in 0..CHUNK_COUNT {
        let start = out.len();
        if let Some(base) = base
            && (0..CHUNK * CHUNK).all(|cell| {
                let i = index(chunk, cell);
                u32::from(base[i]) == material(state[i])
            })
        {
            continue;
        }
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&tick.to_be_bytes());
        out.extend_from_slice(&base_tick.to_be_bytes());
        out.push(chunk as u8);
        out.push(0);
        frame_offsets[frame_count] = start;
        frame_count += 1;
        if let Some(base) = base {
            for cell in 0..CHUNK * CHUNK {
                let i = index(chunk, cell);
                let value = material(state[i]) as u8;
                if value != base[i] {
                    out.extend_from_slice(&(cell as u16).to_be_bytes());
                    out.push(value);
                }
            }
        }
        if base.is_none() || out.len() - start - 4 - HEADER >= CHUNK * CHUNK {
            out.truncate(start + 4 + HEADER);
            out.extend((0..CHUNK * CHUNK).map(|cell| material(state[index(chunk, cell)]) as u8));
        }
        let length = out.len() - start - 4;
        out[start..start + 4].copy_from_slice(&(length as u32).to_be_bytes());
    }
    if out.is_empty() {
        out.extend_from_slice(&(HEADER as u32).to_be_bytes());
        out.extend_from_slice(&tick.to_be_bytes());
        out.extend_from_slice(&base_tick.to_be_bytes());
        out.extend_from_slice(&[EMPTY_DELTA, 0]);
    }
    for &offset in &frame_offsets[..frame_count] {
        out[offset + 4 + HEADER - 1] = frame_count as u8;
    }
}

pub fn apply(
    mut wire: &[u8],
    tick: u32,
    base_tick: u32,
    base: &[u8],
    out: &mut [u8],
) -> Result<(), &'static str> {
    out.copy_from_slice(base);
    if wire.is_empty() {
        return Err("missing snapshot");
    }
    let mut previous = None;
    let mut chunks = 0;
    let mut expected = 0;
    while !wire.is_empty() {
        let (prefix, rest) = wire.split_first_chunk::<4>().ok_or("truncated prefix")?;
        let length = u32::from_be_bytes(*prefix) as usize;
        if !(HEADER..=MAX_MESSAGE_SIZE).contains(&length) || length > rest.len() {
            return Err("invalid length");
        }
        let (frame, remaining) = rest.split_at(length);
        wire = remaining;
        if frame[..4] != tick.to_be_bytes() || frame[4..8] != base_tick.to_be_bytes() {
            return Err("incorrect snapshot or baseline tick");
        }
        if frame[8] == EMPTY_DELTA
            && frame[9] == 0
            && frame.len() == HEADER
            && chunks == 0
            && wire.is_empty()
            && base_tick != FULL
        {
            return Ok(());
        }
        let declared = frame[9] as usize;
        if !(1..=CHUNK_COUNT).contains(&declared) || (expected != 0 && expected != declared) {
            return Err("invalid snapshot chunk count");
        }
        expected = declared;
        let chunk = frame[8] as usize;
        if chunk >= CHUNK_COUNT || previous.is_some_and(|last| last >= chunk) {
            return Err("invalid chunk order");
        }
        previous = Some(chunk);
        chunks += 1;
        let payload = &frame[HEADER..];
        if payload.len() == CHUNK * CHUNK {
            for (cell, &value) in payload.iter().enumerate() {
                write(out, chunk, cell, value)?;
            }
        } else {
            if base_tick == FULL
                || payload.is_empty()
                || payload.len() > CHUNK * CHUNK
                || !payload.len().is_multiple_of(3)
            {
                return Err("invalid delta");
            }
            let mut last = None;
            for entry in payload.as_chunks::<3>().0 {
                let cell = u16::from_be_bytes([entry[0], entry[1]]) as usize;
                if last.is_some_and(|last| last >= cell) {
                    return Err("invalid cell order");
                }
                write(out, chunk, cell, entry[2])?;
                last = Some(cell);
            }
        }
    }
    if chunks != expected || (base_tick == FULL && chunks != CHUNK_COUNT) {
        return Err("incomplete snapshot");
    }
    Ok(())
}

fn write(out: &mut [u8], chunk: usize, cell: usize, value: u8) -> Result<(), &'static str> {
    if cell >= CHUNK * CHUNK || u32::from(value) > WALL {
        return Err("invalid cell");
    }
    out[index(chunk, cell)] = value;
    Ok(())
}

pub fn projection(state: &[u32], out: &mut [u8]) {
    assert_eq!(out.len(), CELLS);
    for (out, &state) in out.iter_mut().zip(state) {
        *out = material(state) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        scenario::{Model, scenario},
        simulation::Simulation,
    };

    #[test]
    fn no_change_still_publishes_the_new_baseline_tick() {
        let state = scenario(19);
        let mut base = vec![0; CELLS];
        let mut out = base.clone();
        let mut wire = Vec::new();
        projection(&state, &mut base);
        encode(Some(&base), &state, 6, 3, &mut wire);
        assert_eq!(wire.len(), 4 + HEADER);
        apply(&wire, 6, 3, &base, &mut out).unwrap();
        assert_eq!(base, out);
        assert!(apply(&wire, 6, 0, &base, &mut out).is_err());
    }

    #[test]
    fn full_and_delta_restore_the_grid() {
        let mut sim = Simulation::new(scenario(99));
        let blank = vec![0; CELLS];
        let mut baseline = blank.clone();
        let mut restored = blank.clone();
        let mut expected = blank.clone();
        let mut wire = Vec::new();
        encode(None, &sim.state, 10, FULL, &mut wire);
        apply(&wire, 10, FULL, &blank, &mut baseline).unwrap();
        projection(&sim.state, &mut expected);
        assert_eq!(baseline, expected);
        sim.step(Model::Hybrid, 99, 11, false);
        encode(Some(&baseline), &sim.state, 11, 10, &mut wire);
        apply(&wire, 11, 10, &baseline, &mut restored).unwrap();
        projection(&sim.state, &mut expected);
        assert_eq!(restored, expected);
        assert!(apply(&wire, 11, 9, &baseline, &mut restored).is_err());
        let first = 4 + u32::from_be_bytes(wire[..4].try_into().unwrap()) as usize;
        assert!(first < wire.len());
        assert!(apply(&wire[..first], 11, 10, &baseline, &mut restored).is_err());
        assert!(apply(&wire[..wire.len() - 1], 11, 10, &baseline, &mut restored).is_err());
    }
}
