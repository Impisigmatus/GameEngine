struct Params {
    model: u32,
    seed: u32,
    tick: u32,
    flow: u32,
}

@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read_write> destination: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;

const GRAVITY = array<u32, 6>(0u, 8u, 3u, 10u, 12u, 4u);
const SPREAD = array<u32, 6>(0u, 15u, 5u, 12u, 7u, 4u);

fn mix_bits(input: u32) -> u32 {
    var value = input ^ (input >> 16u);
    value *= 0x7feb352du;
    value ^= value >> 15u;
    value *= 0x846ca68bu;
    return value ^ (value >> 16u);
}

fn material(state: u32) -> u32 {
    return state & 7u;
}

fn accelerate(state: u32) -> u32 {
    let kind = material(state);
    if kind == 0u || kind == 6u {
        return state;
    }
    let velocity = min(((state >> 3u) & 15u) + GRAVITY[kind], 15u);
    let displacement = ((state >> 7u) & 15u) + velocity;
    return kind | (velocity << 3u) | (displacement << 7u);
}

fn transfer(block: ptr<function, array<u32, 4>>, source_slot: u32, target_slot: u32, allowed: bool) -> bool {
    if allowed && material((*block)[target_slot]) == 0u {
        (*block)[target_slot] = (*block)[source_slot] & 0x7ffu;
        (*block)[source_slot] = 0u;
        return true;
    }
    return false;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = 2u * id.x + (params.tick & 1u);
    let y = 2u * id.y + ((params.tick >> 1u) & 1u);
    let right = (x + 1u) % 256u;
    let bottom = ((y + 1u) % 256u) * 256u;
    let indices = array<u32, 4>(y * 256u + x, y * 256u + right, bottom + x, bottom + right);
    let noise = mix_bits(params.seed ^ indices[0] ^ mix_bits(params.tick));
    var block: array<u32, 4>;
    for (var i = 0u; i < 4u; i++) {
        block[i] = source[indices[i]];
        if params.model != 0u {
            block[i] = accelerate(block[i]);
        }
    }
    let eligible = array<bool, 2>(material(block[0]) != 0u, material(block[1]) != 0u);
    for (var order = 0u; order < 2u; order++) {
        let column = (noise & 1u) ^ order;
        let state = block[column];
        let kind = material(state);
        if !eligible[column] || kind == 6u {
            continue;
        }
        let ready = params.model == 0u || (state >> 7u) >= 16u;
        if transfer(&block, column, column + 2u, ready) {
            continue;
        }
        let can_spread = ((noise >> (4u + column * 4u)) & 15u) < SPREAD[kind];
        let open_corner = material(block[column + 2u]) != 6u || material(block[column ^ 1u]) != 6u;
        if transfer(&block, column, (column ^ 1u) + 2u, can_spread && open_corner && (ready || params.model == 2u)) {
            continue;
        }
        if material(block[column + 2u]) != 0u {
            if params.model == 1u || kind > 2u || !transfer(&block, column, column ^ 1u, can_spread) {
                block[column] = kind;
            }
        }
    }
    for (var i = 0u; i < 4u; i++) {
        var state = block[i];
        if (state >> 7u) >= 16u {
            state = (state & 127u) | (15u << 7u);
        }
        let cell_x = indices[i] % 256u;
        let cell_y = indices[i] / 256u;
        if params.flow != 0u {
            if cell_y == 2u && cell_x >= 16u && cell_x < 240u && material(state) == 0u {
                state = 1u + (cell_x / 16u + params.tick / 60u) % 5u;
            }
            if cell_y == 254u && material(state) != 6u {
                state = 0u;
            }
        }
        destination[indices[i]] = state;
    }
}
